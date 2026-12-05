use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};

use crate::player::error::{PlayerError, Result};

/// Snapshot of the audio engine state for rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackState {
    pub playing: bool,
    pub paused: bool,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub volume: f32,
    pub track: Option<usize>,
}

/// Native audio engine backed by rodio.
///
/// Owns the output stream and a single sink, so switching tracks always
/// replaces the current source. The stream handle must outlive the sink,
/// which the struct layout guarantees by declaration order.
pub struct AudioEngine {
    stream: Option<OutputStream>,
    sink: Option<Sink>,
    volume: f32,
    duration: Option<Duration>,
    track: Option<usize>,
}

impl AudioEngine {
    pub fn new() -> Result<Self> {
        Ok(Self {
            stream: None,
            sink: None,
            volume: 1.0,
            duration: None,
            track: None,
        })
    }

    /// Lazily open the output device on first playback.
    fn ensure_device(&mut self) -> Result<()> {
        if self.stream.is_none() {
            let stream = OutputStreamBuilder::open_default_stream()
                .map_err(|err| PlayerError::Audio(format!("cannot open audio output: {err}")))?;
            let sink = Sink::connect_new(stream.mixer());
            sink.set_volume(self.volume);
            self.stream = Some(stream);
            self.sink = Some(sink);
        }
        Ok(())
    }

    /// Load and start a track, replacing whatever is currently playing.
    pub fn play_file(&mut self, path: &Path, index: Option<usize>) -> Result<()> {
        self.ensure_device()?;
        let sink = self
            .sink
            .as_ref()
            .ok_or_else(|| PlayerError::Audio("audio output is not ready".into()))?;
        sink.clear();
        let file = File::open(path).map_err(|err| PlayerError::Io {
            path: path.display().to_string(),
            source: err,
        })?;
        let source = Decoder::try_from(BufReader::new(file)).map_err(|err| {
            PlayerError::Audio(format!("cannot decode `{}`: {err}", path.display()))
        })?;
        self.duration = source.total_duration();
        sink.append(source);
        sink.play();
        self.track = index;
        Ok(())
    }

    pub fn toggle_pause(&mut self) {
        if let Some(sink) = &self.sink {
            if sink.is_paused() {
                sink.play();
            } else {
                sink.pause();
            }
        }
    }

    pub fn pause(&mut self) {
        if let Some(sink) = &self.sink {
            sink.pause();
        }
    }

    pub fn resume(&mut self) {
        if let Some(sink) = &self.sink {
            sink.play();
        }
    }

    /// Seek to an absolute position.
    pub fn seek(&mut self, position: Duration) -> Result<()> {
        let sink = self
            .sink
            .as_ref()
            .ok_or_else(|| PlayerError::Audio("nothing is playing".into()))?;
        sink.try_seek(position)
            .map_err(|err| PlayerError::Audio(format!("cannot seek: {err}")))
    }

    /// Move the playback position by a signed delta, clamped to the track.
    pub fn seek_by(&mut self, delta: Duration, forward: bool) -> Result<()> {
        let current = self.position();
        let target = if forward {
            let max = self.duration.unwrap_or(current + delta);
            (current + delta).min(max)
        } else {
            current.saturating_sub(delta)
        };
        self.seek(target)
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 2.0);
        if let Some(sink) = &self.sink {
            sink.set_volume(self.volume);
        }
    }

    pub fn change_volume(&mut self, delta: f32) {
        self.set_volume(self.volume + delta);
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn position(&self) -> Duration {
        self.sink
            .as_ref()
            .map(Sink::get_pos)
            .unwrap_or(Duration::ZERO)
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn is_paused(&self) -> bool {
        self.sink.as_ref().map(Sink::is_paused).unwrap_or(false)
    }

    /// True when the sink exists and has no queued source left.
    pub fn finished(&self) -> bool {
        self.sink.as_ref().map(Sink::empty).unwrap_or(false)
    }

    pub fn state(&self) -> PlaybackState {
        PlaybackState {
            playing: self.sink.is_some(),
            paused: self.is_paused(),
            position: self.position(),
            duration: self.duration,
            volume: self.volume,
            track: self.track,
        }
    }

    pub fn stop(&mut self) {
        if let Some(sink) = &self.sink {
            sink.stop();
        }
        self.sink = None;
        self.stream = None;
        self.track = None;
        self.duration = None;
    }
}

/// Progress ratio in `0.0..=1.0` for a position inside a duration.
pub fn ratio(position: Duration, duration: Option<Duration>) -> f32 {
    match duration {
        Some(total) if total.as_millis() > 0 => {
            (position.as_secs_f64() / total.as_secs_f64()).clamp(0.0, 1.0) as f32
        }
        _ => 0.0,
    }
}

/// Format a duration as `mm:ss`, or `h:mm:ss` past an hour.
pub fn format_duration(duration: Duration) -> String {
    let total = duration.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// A single playable entry in a queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    /// Local file to play, or the cache target for a remote track.
    pub path: PathBuf,
    pub title: String,
    pub duration: Option<Duration>,
    /// Paired lyric file, when one exists next to the audio.
    pub lyrics: Option<PathBuf>,
    /// Source URL for tracks that are not on disk yet.
    pub remote_url: Option<String>,
    /// Source URL for a lyric file that must be fetched before it can be read.
    pub lyrics_url: Option<String>,
}

impl Track {
    pub fn new(path: PathBuf) -> Self {
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        Self {
            path,
            title,
            duration: None,
            lyrics: None,
            remote_url: None,
            lyrics_url: None,
        }
    }

    /// True when the audio has to be fetched before it can be decoded.
    pub fn needs_fetch(&self) -> bool {
        self.remote_url.is_some() && !self.path.is_file()
    }
}

/// An ordered list of tracks with a current index.
#[derive(Debug, Clone, Default)]
pub struct Queue {
    tracks: Vec<Track>,
    current: Option<usize>,
}

impl Queue {
    pub fn new(tracks: Vec<Track>) -> Self {
        let current = (!tracks.is_empty()).then_some(0);
        Self { tracks, current }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.and_then(|index| self.tracks.get(index))
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn set_current(&mut self, index: usize) -> Option<&Track> {
        if index < self.tracks.len() {
            self.current = Some(index);
            self.tracks.get(index)
        } else {
            None
        }
    }

    /// Advance one track; returns `None` at the end of the queue.
    pub fn advance(&mut self) -> Option<&Track> {
        let next = self.current.map(|index| index + 1).unwrap_or(0);
        self.set_current(next)
    }

    /// Step back one track; returns `None` at the start of the queue.
    pub fn retreat(&mut self) -> Option<&Track> {
        let current = self.current?;
        if current == 0 {
            return None;
        }
        self.set_current(current - 1)
    }
}

/// Shared handle for the engine, so the UI and audio thread can share state.
pub type SharedEngine = Arc<std::sync::Mutex<AudioEngine>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_is_clamped() {
        assert_eq!(
            ratio(Duration::from_secs(30), Some(Duration::from_secs(60)),),
            0.5
        );
        assert_eq!(
            ratio(Duration::from_secs(90), Some(Duration::from_secs(60)),),
            1.0
        );
        assert_eq!(ratio(Duration::from_secs(1), None), 0.0);
        assert_eq!(ratio(Duration::from_secs(1), Some(Duration::ZERO)), 0.0);
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn queue_navigates() {
        let tracks = vec![
            Track::new(PathBuf::from("/a.mp3")),
            Track::new(PathBuf::from("/b.mp3")),
            Track::new(PathBuf::from("/c.mp3")),
        ];
        let mut queue = Queue::new(tracks);
        assert_eq!(queue.current_index(), Some(0));
        assert!(queue.advance().is_some());
        assert_eq!(queue.current_index(), Some(1));
        assert!(queue.advance().is_some());
        assert!(queue.advance().is_none());
        assert_eq!(queue.current_index(), Some(2));
        assert!(queue.retreat().is_some());
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn empty_queue_has_no_current() {
        let mut queue = Queue::new(Vec::new());
        assert!(queue.is_empty());
        assert!(queue.current().is_none());
        assert!(queue.advance().is_none());
        assert!(queue.retreat().is_none());
    }

    #[test]
    fn track_title_defaults_to_filename() {
        let track = Track::new(PathBuf::from("/music/song.flac"));
        assert_eq!(track.title, "song.flac");
    }
}
