use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;

use crate::domain::lrc::Lyrics;
use crate::player::engine::{AudioEngine, Track};
use crate::player::error::{PlayerError, Result};
use crate::player::remote::{RemoteCache, RemoteTrack};
use crate::player::scan::load_lyrics;
use crate::player::ui::{LYRIC_NEXT, LYRIC_PREV, PlayerView, TrackList, render};

/// Seek step for `j` / `k`, matching the original project's 15 seconds.
const SEEK_STEP: Duration = Duration::from_secs(15);
/// Volume step for `+` / `-`.
const VOLUME_STEP: f32 = 0.05;
/// How often the interface refreshes and playback state is polled.
const TICK: Duration = Duration::from_millis(50);

/// Options controlling the player's optional features.
#[derive(Debug, Clone, Default)]
pub struct PlayerOptions {
    /// Directory or file holding the cover image.
    pub cover: Option<PathBuf>,
    /// Title of the work being played, shown in the header.
    pub work_title: Option<String>,
    /// Whether to attempt cover art rendering at all.
    pub show_cover: bool,
}

/// Per-track lyric cache so switching back and forth stays instant.
struct LyricCache {
    index: Option<usize>,
    lyrics: Option<Lyrics>,
}

/// The interactive terminal player.
pub struct PlayerApp {
    engine: AudioEngine,
    tracks: Vec<Track>,
    index: usize,
    options: PlayerOptions,
    lyrics: LyricCache,
    cover: Option<StatefulProtocol>,
    cache: Option<Arc<RemoteCache>>,
    /// Set while a remote track is being fetched into the cache.
    buffering: bool,
    /// Receives the outcome of an in-flight remote fetch.
    pending: Option<Receiver<Result<PathBuf>>>,
    /// Receives the lyric file for a remote track, fetched after the audio.
    pending_lyrics: Option<Receiver<Result<PathBuf>>>,
    error: Option<String>,
    /// Whether the track list overlay is open.
    show_list: bool,
    /// Highlighted row inside the track list overlay.
    list_cursor: usize,
    quit: bool,
}

impl PlayerApp {
    pub fn new(tracks: Vec<Track>, options: PlayerOptions) -> Result<Self> {
        if tracks.is_empty() {
            return Err(PlayerError::Audio("no playable tracks were found".into()));
        }
        Ok(Self {
            engine: AudioEngine::new()?,
            tracks,
            index: 0,
            options,
            lyrics: LyricCache {
                index: None,
                lyrics: None,
            },
            cover: None,
            cache: None,
            buffering: false,
            pending: None,
            pending_lyrics: None,
            error: None,
            show_list: false,
            list_cursor: 0,
            quit: false,
        })
    }

    /// Attach a remote cache so tracks without a local file stream on demand.
    pub fn with_cache(mut self, cache: Arc<RemoteCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Run the player until the user quits.
    ///
    /// The terminal is restored even when the loop returns an error, and a
    /// panic hook covers the case where rendering itself panics.
    pub fn run(&mut self) -> Result<()> {
        let mut terminal = setup_terminal()?;
        install_panic_hook();
        if self.options.show_cover {
            let picker = picker();
            self.prepare_cover(&picker);
        }
        let result = self.event_loop(&mut terminal);
        let restored = restore_terminal(&mut terminal);
        result.and(restored)
    }

    fn event_loop(&mut self, terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
        self.start_current();
        loop {
            self.poll_buffering();
            self.poll_lyrics();
            self.advance_if_finished()?;
            let view = self.view();
            let mut cover = self.cover.take();
            let draw = terminal
                .draw(|frame| render(frame, &view, cover.as_mut()))
                .map_err(|err| PlayerError::Terminal(err.to_string()));
            self.cover = cover;
            draw?;
            if event::poll(TICK).map_err(terminal_error)? {
                match event::read().map_err(terminal_error)? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        self.handle_key(key)?;
                    }
                    _ => {}
                }
            }
            if self.quit {
                break;
            }
        }
        Ok(())
    }

    fn view(&self) -> PlayerView {
        let lines = match &self.lyrics.lyrics {
            Some(lyrics) => {
                let t_ms = self.engine.position().as_millis() as i64;
                lyrics.sample(t_ms, LYRIC_PREV, LYRIC_NEXT).lines
            }
            None => vec![String::new(); LYRIC_PREV + LYRIC_NEXT + 1],
        };
        PlayerView {
            title: self.tracks[self.index].title.clone(),
            work_title: self.options.work_title.clone(),
            lyrics: lines,
            position: self.engine.position(),
            duration: self.engine.duration(),
            volume: self.engine.volume(),
            paused: self.engine.is_paused(),
            track_index: Some(self.index),
            track_count: self.tracks.len(),
            buffering: self.buffering,
            error: self.error.clone(),
            list: self.show_list.then(|| TrackList {
                titles: self.tracks.iter().map(|t| t.title.clone()).collect(),
                cursor: self.list_cursor,
                current: self.index,
            }),
        }
    }

    /// Start the current track, queueing a remote fetch when needed.
    fn start_current(&mut self) {
        let track = self.tracks[self.index].clone();
        self.error = None;
        self.pending_lyrics = None;
        if !track.needs_fetch() {
            self.buffering = false;
            self.pending = None;
            if let Err(err) = self.engine.play_file(&track.path, Some(self.index)) {
                self.error = Some(err.to_string());
                return;
            }
            self.prepare_lyrics(&track);
            return;
        }
        self.reset_lyrics();
        let Some(cache) = &self.cache else {
            self.buffering = false;
            self.error = Some(format!(
                "`{}` is not downloaded; run `asmrone-master dl` first",
                track.title
            ));
            return;
        };
        let remote = RemoteTrack {
            url: track.remote_url.clone().unwrap_or_default(),
            cache_path: track.path.clone(),
        };
        self.pending = cache.request(&remote).ok();
        self.buffering = self.pending.is_some();
        if !self.buffering {
            self.error = Some("cannot start the download worker".into());
            return;
        }
        // The lyric request queues behind the audio, so it lands first in line
        // for the next free slot and shows up shortly after playback starts.
        self.prepare_lyrics(&track);
        self.prefetch_next();
    }

    /// Warm the cache for the next track so auto-advance is seamless.
    fn prefetch_next(&self) {
        let Some(cache) = &self.cache else {
            return;
        };
        let Some(next) = self.tracks.get(self.index + 1) else {
            return;
        };
        let Some(url) = next.remote_url.clone() else {
            return;
        };
        if next.path.is_file() {
            return;
        }
        cache.prefetch(RemoteTrack {
            url,
            cache_path: next.path.clone(),
        });
    }

    /// Consume a finished fetch and start playback, or record the failure.
    fn poll_buffering(&mut self) {
        let Some(pending) = &self.pending else {
            return;
        };
        let outcome = match pending.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                self.buffering = false;
                self.error = Some("the download worker stopped".into());
                return;
            }
        };
        self.pending = None;
        self.buffering = false;
        match outcome {
            Ok(path) => {
                if let Err(err) = self.engine.play_file(&path, Some(self.index)) {
                    self.error = Some(err.to_string());
                }
            }
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    /// Load a downloaded lyric file once the background fetch finishes.
    fn poll_lyrics(&mut self) {
        let Some(pending) = &self.pending_lyrics else {
            return;
        };
        let outcome = match pending.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.pending_lyrics = None;
                return;
            }
        };
        self.pending_lyrics = None;
        if let Ok(path) = outcome {
            self.lyrics.lyrics = load_lyrics(&path, self.total_ms());
        }
    }

    fn total_ms(&self) -> i64 {
        self.engine
            .duration()
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0)
    }

    /// Forget the cached lyrics so the next track starts with a blank pane.
    fn reset_lyrics(&mut self) {
        self.lyrics.index = None;
        self.lyrics.lyrics = None;
    }

    /// Load lyrics for the current track, fetching a remote subtitle if needed.
    fn prepare_lyrics(&mut self, track: &Track) {
        if self.lyrics.index == Some(self.index) {
            return;
        }
        self.lyrics.index = Some(self.index);
        self.lyrics.lyrics = None;
        if let Some(path) = &track.lyrics
            && path.is_file()
        {
            self.lyrics.lyrics = load_lyrics(path, self.total_ms());
            return;
        }
        let (Some(url), Some(path), Some(cache)) =
            (track.lyrics_url.clone(), track.lyrics.clone(), &self.cache)
        else {
            return;
        };
        if let Ok(pending) = cache.request(&RemoteTrack {
            url,
            cache_path: path,
        }) {
            self.pending_lyrics = Some(pending);
        }
    }

    /// Auto-advance when the sink drains, stopping at the end of the queue.
    fn advance_if_finished(&mut self) -> Result<()> {
        if self.buffering || !self.engine.finished() || self.engine.is_paused() {
            return Ok(());
        }
        if self.index + 1 < self.tracks.len() {
            self.index += 1;
            self.start_current();
        }
        Ok(())
    }

    fn switch(&mut self, next: bool) -> Result<()> {
        let target = if next {
            self.index + 1
        } else {
            self.index.checked_sub(1).unwrap_or(self.index)
        };
        if target >= self.tracks.len() || target == self.index {
            return Ok(());
        }
        self.index = target;
        self.start_current();
        Ok(())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if self.show_list {
            return self.handle_list_key(key);
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Char(' ') => self.engine.toggle_pause(),
            KeyCode::Char('j') => self.engine.seek_by(SEEK_STEP, true)?,
            KeyCode::Char('k') => self.engine.seek_by(SEEK_STEP, false)?,
            KeyCode::Char('l') => self.switch(true)?,
            KeyCode::Char('h') => self.switch(false)?,
            KeyCode::Char('t') | KeyCode::Tab => self.open_list(),
            KeyCode::Char('+') | KeyCode::Char('=') => self.engine.change_volume(VOLUME_STEP),
            KeyCode::Char('-') => self.engine.change_volume(-VOLUME_STEP),
            KeyCode::Right => self.engine.seek_by(SEEK_STEP, true)?,
            KeyCode::Left => self.engine.seek_by(SEEK_STEP, false)?,
            _ => {}
        }
        Ok(())
    }

    /// Show the track list, starting the cursor on the current track.
    fn open_list(&mut self) {
        self.list_cursor = self.index;
        self.show_list = true;
    }

    /// Keys handled while the track list overlay owns the screen.
    fn handle_list_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('t') | KeyCode::Tab => self.show_list = false,
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Up | KeyCode::Char('k') => {
                self.list_cursor = self.list_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.list_cursor + 1 < self.tracks.len() {
                    self.list_cursor += 1;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let target = self.list_cursor;
                self.show_list = false;
                if target != self.index {
                    self.index = target;
                    self.start_current();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Prepare cover art once the terminal capabilities are known.
    fn prepare_cover(&mut self, picker: &Picker) {
        let Some(path) = &self.options.cover else {
            return;
        };
        let candidate = if path.is_dir() {
            find_image(path)
        } else {
            Some(path.clone())
        };
        let Some(candidate) = candidate else {
            return;
        };
        let Ok(reader) = image::ImageReader::open(&candidate) else {
            return;
        };
        let Ok(image) = reader.decode() else {
            return;
        };
        self.cover = Some(picker.new_resize_protocol(image));
    }
}

/// Locate a cover image inside a work directory.
pub fn find_image(dir: &std::path::Path) -> Option<PathBuf> {
    const NAMES: &[&str] = &["cover.jpg", "cover.png", "cover.jpeg", "cover.webp"];
    for name in NAMES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    std::fs::read_dir(dir).ok().and_then(|entries| {
        entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|path| {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "jpg" | "jpeg" | "png" | "webp"
                        )
                    })
                    .unwrap_or(false)
            })
    })
}

/// Query terminal graphics support, falling back to a fixed font size.
fn picker() -> Picker {
    Picker::from_query_stdio().unwrap_or_else(|_| Picker::from_fontsize((8, 16)))
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode().map_err(terminal_error)?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(terminal_error)?;
    Terminal::new(CrosstermBackend::new(stdout))
        .map_err(|err| PlayerError::Terminal(err.to_string()))
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode().map_err(terminal_error)?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen).map_err(terminal_error)?;
    terminal
        .show_cursor()
        .map_err(|err| PlayerError::Terminal(err.to_string()))?;
    Ok(())
}

fn terminal_error(err: io::Error) -> PlayerError {
    PlayerError::Terminal(err.to_string())
}

/// Restore the terminal before a panic unwinds, so the user is never left in
/// the alternate screen with raw mode enabled.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("asmrone-app-{name}-{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(&root).expect("mkdir");
        root
    }

    #[test]
    fn finds_named_cover_first() {
        let root = temp_root("cover");
        fs::write(root.join("other.png"), b"").expect("write");
        fs::write(root.join("cover.jpg"), b"").expect("write");
        let found = find_image(&root).expect("cover");
        assert!(found.ends_with("cover.jpg"));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn falls_back_to_any_image() {
        let root = temp_root("anycover");
        fs::write(root.join("art.webp"), b"").expect("write");
        let found = find_image(&root).expect("cover");
        assert!(found.ends_with("art.webp"));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_cover_returns_none() {
        let root = temp_root("nocover");
        fs::write(root.join("a.txt"), b"").expect("write");
        assert!(find_image(&root).is_none());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rejects_empty_queue() {
        assert!(PlayerApp::new(Vec::new(), PlayerOptions::default()).is_err());
    }
}
