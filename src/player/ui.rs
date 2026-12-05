use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Gauge, Paragraph};
use ratatui_image::protocol::StatefulProtocol;
use ratatui_image::{Resize, StatefulImage};

use crate::player::engine::{format_duration, ratio};

/// Number of lyric lines shown above and below the current line.
pub const LYRIC_PREV: usize = 2;
pub const LYRIC_NEXT: usize = 2;

/// Accent colour used across the player.
const ACCENT: Color = Color::Rgb(0x7A, 0xA2, 0xF7);
const DIM: Color = Color::Rgb(0x6C, 0x70, 0x86);

/// The track list overlay: every title, the highlighted row, and the playing one.
pub struct TrackList {
    pub titles: Vec<String>,
    pub cursor: usize,
    pub current: usize,
}

/// Everything the UI needs to draw one frame.
pub struct PlayerView {
    pub title: String,
    pub work_title: Option<String>,
    pub lyrics: Vec<String>,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub volume: f32,
    pub paused: bool,
    pub track_index: Option<usize>,
    pub track_count: usize,
    /// Set while a remote track is being downloaded into the cache.
    pub buffering: bool,
    /// A user-facing message shown instead of the lyric pane.
    pub error: Option<String>,
    /// Set while the track list overlay is open.
    pub list: Option<TrackList>,
}

impl PlayerView {
    /// The window of lyric lines around the current one.
    ///
    /// The active line is the last non-empty entry in the leading half of
    /// the window, so the highlight follows playback even when a lyric
    /// window is padded with blanks.
    pub fn active_index(&self) -> Option<usize> {
        self.lyrics
            .iter()
            .enumerate()
            .filter(|(index, _)| *index <= LYRIC_PREV)
            .filter(|(_, text)| !text.is_empty())
            .map(|(index, _)| index)
            .next_back()
    }
}

/// Draw the whole player interface.
pub fn render(frame: &mut Frame, view: &PlayerView, cover: Option<&mut StatefulProtocol>) {
    let area = frame.area();
    let has_cover = cover.is_some();
    let outer = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .split(area);

    render_header(frame, outer[0], view);

    let body = if has_cover {
        let columns =
            Layout::horizontal([Constraint::Length(34), Constraint::Min(20)]).split(outer[1]);
        if let Some(cover) = cover {
            let inner = columns[0];
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(DIM));
            let inner = block.inner(inner);
            frame.render_widget(block, columns[0]);
            frame.render_stateful_widget(
                StatefulImage::<StatefulProtocol>::new().resize(Resize::Fit(None)),
                inner,
                cover,
            );
        }
        columns[1]
    } else {
        outer[1]
    };
    render_lyrics(frame, body, view);
    render_progress(frame, outer[2], view);
    render_hints(frame, outer[3], view);
    if let Some(list) = &view.list {
        render_track_list(frame, area, list);
    }
}

/// Draw the track list as a centred popup over the lyric pane.
fn render_track_list(frame: &mut Frame, area: Rect, list: &TrackList) {
    let width = area.width.saturating_sub(4).clamp(20, 60).min(area.width);
    let rows = list
        .titles
        .len()
        .min(area.height.saturating_sub(4) as usize);
    let height = (rows as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT))
        .title(Line::from(Span::styled(
            " tracks ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let visible = inner.height as usize;
    let start = list
        .cursor
        .saturating_sub(visible.saturating_sub(1))
        .min(list.titles.len().saturating_sub(visible));
    let mut lines = Vec::with_capacity(visible);
    for (offset, title) in list.titles.iter().enumerate().skip(start).take(visible) {
        let playing = offset == list.current;
        let selected = offset == list.cursor;
        let marker = if playing { "▶ " } else { "  " };
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else if playing {
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        lines.push(Line::from(Span::styled(
            format!("{marker}{}  {title}", offset + 1),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_header(frame: &mut Frame, area: Rect, view: &PlayerView) {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(DIM))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "ASMR",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" player "),
        ]));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let status = if view.buffering {
        Span::styled("⟳ buffering", Style::default().fg(Color::Cyan))
    } else if view.paused {
        Span::styled("⏸ paused", Style::default().fg(Color::Yellow))
    } else {
        Span::styled("▶ playing", Style::default().fg(Color::Green))
    };
    let counter = match (view.track_index, view.track_count) {
        (Some(index), count) if count > 0 => {
            format!("{}/{}", index + 1, count)
        }
        _ => String::new(),
    };
    let title = match &view.work_title {
        Some(work) => format!("{}  ·  {}", view.title, work),
        None => view.title.clone(),
    };
    let line = Line::from(vec![
        Span::styled(
            title,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        status,
        Span::raw("  "),
        Span::styled(counter, Style::default().fg(DIM)),
    ]);
    let paragraph = Paragraph::new(line).alignment(Alignment::Left);
    frame.render_widget(paragraph, inner);
}

fn render_lyrics(frame: &mut Frame, area: Rect, view: &PlayerView) {
    if let Some(error) = &view.error {
        let paragraph = Paragraph::new(vec![
            Line::from(Span::styled(
                "⚠  cannot play this track",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                error.clone(),
                Style::default().fg(Color::Gray),
            )),
        ])
        .alignment(Alignment::Center);
        frame.render_widget(paragraph, area);
        return;
    }
    if view.buffering {
        let paragraph = Paragraph::new(vec![
            Line::from(Span::styled(
                "⟳  downloading this track…",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "playback starts automatically once it is ready",
                Style::default().fg(DIM),
            )),
        ])
        .alignment(Alignment::Center);
        frame.render_widget(paragraph, area);
        return;
    }
    let active = view.active_index();
    let mut lines: Vec<Line> = Vec::with_capacity(view.lyrics.len());
    for (index, text) in view.lyrics.iter().enumerate() {
        let style = match active {
            Some(active) if index == active => {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            }
            Some(active) if index < active => Style::default().fg(DIM),
            Some(_) => Style::default().fg(Color::Gray),
            None => Style::default().fg(DIM),
        };
        let marker = match active {
            Some(active) if index == active => "▸ ",
            _ => "  ",
        };
        lines.push(Line::from(vec![
            Span::styled(marker, Style::default().fg(ACCENT)),
            Span::styled(text.clone(), style),
        ]));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "no lyrics for this track",
            Style::default().fg(DIM),
        )));
    }
    let paragraph = Paragraph::new(lines).alignment(Alignment::Center);
    frame.render_widget(paragraph, area);
}

fn render_progress(frame: &mut Frame, area: Rect, view: &PlayerView) {
    let total = view
        .duration
        .map(format_duration)
        .unwrap_or_else(|| "--:--".into());
    let remaining = view
        .duration
        .map(|duration| format_duration(duration.saturating_sub(view.position)))
        .unwrap_or_else(|| "--:--".into());
    let label = format!(
        "{} / {}   -{}   vol {}%",
        format_duration(view.position),
        total,
        remaining,
        (view.volume * 100.0).round() as i64
    );
    let gauge = Gauge::default()
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(DIM)),
        )
        .gauge_style(Style::default().fg(ACCENT))
        .ratio(ratio(view.position, view.duration) as f64)
        .label(Span::styled(label, Style::default().fg(Color::White)));
    frame.render_widget(gauge, area);
}

fn render_hints(frame: &mut Frame, area: Rect, view: &PlayerView) {
    let percent = (ratio(view.position, view.duration) * 100.0).round() as u8;
    let hints = Line::from(vec![
        Span::styled("space", Style::default().fg(ACCENT)),
        Span::styled(" pause  ", Style::default().fg(DIM)),
        Span::styled("h/l", Style::default().fg(ACCENT)),
        Span::styled(" track  ", Style::default().fg(DIM)),
        Span::styled("t", Style::default().fg(ACCENT)),
        Span::styled(" list  ", Style::default().fg(DIM)),
        Span::styled("j/k", Style::default().fg(ACCENT)),
        Span::styled(" seek  ", Style::default().fg(DIM)),
        Span::styled("+/-", Style::default().fg(ACCENT)),
        Span::styled(" volume  ", Style::default().fg(DIM)),
        Span::styled("q", Style::default().fg(ACCENT)),
        Span::styled(" quit  ", Style::default().fg(DIM)),
        Span::styled(format!("{percent:>3}%"), Style::default().fg(ACCENT)),
    ]);
    frame.render_widget(Paragraph::new(hints), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn view() -> PlayerView {
        PlayerView {
            title: "track one".into(),
            work_title: Some("RJ123456".into()),
            lyrics: vec![
                "".into(),
                "line one".into(),
                "line two".into(),
                "".into(),
                "".into(),
            ],
            position: Duration::from_secs(30),
            duration: Some(Duration::from_secs(120)),
            volume: 1.0,
            paused: false,
            track_index: Some(0),
            track_count: 3,
            buffering: false,
            error: None,
            list: None,
        }
    }

    #[test]
    fn active_line_is_last_filled_before_marker() {
        let v = view();
        assert_eq!(v.active_index(), Some(2));
    }

    #[test]
    fn active_line_is_none_when_all_blank() {
        let mut v = view();
        v.lyrics = vec![String::new(); 5];
        assert_eq!(v.active_index(), None);
    }

    #[test]
    fn renders_without_cover() {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("terminal");
        let v = view();
        terminal
            .draw(|frame| render(frame, &v, None))
            .expect("draw");
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol().to_string())
            .collect();
        assert!(text.contains("track one"));
        assert!(text.contains("line two"));
    }

    #[test]
    fn renders_narrow_terminal() {
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("terminal");
        let v = view();
        terminal
            .draw(|frame| render(frame, &v, None))
            .expect("draw");
    }

    #[test]
    fn renders_track_list_overlay() {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("terminal");
        let mut v = view();
        v.list = Some(TrackList {
            titles: vec!["track one".into(), "track two".into(), "track three".into()],
            cursor: 1,
            current: 0,
        });
        terminal
            .draw(|frame| render(frame, &v, None))
            .expect("draw");
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol().to_string())
            .collect();
        assert!(text.contains("tracks"));
        assert!(text.contains("track two"));
    }
}
