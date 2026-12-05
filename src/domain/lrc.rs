use std::path::Path;

/// One timed lyric line, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: i64,
    pub text: String,
}

/// Result of sampling the lyrics at a playback position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricSample {
    /// Progress toward the next line, in `0..=100`.
    pub progress: u8,
    /// The window of lines around the current one, with blanks for out-of-range.
    pub lines: Vec<String>,
}

/// A parsed LRC document.
#[derive(Debug, Clone)]
pub struct Lyrics {
    lines: Vec<LyricLine>,
    total_time_ms: i64,
}

impl Lyrics {
    pub fn from_lines(lines: Vec<LyricLine>, total_time_ms: i64) -> Self {
        let mut lines = lines;
        lines.sort_by_key(|line| line.time_ms);
        Self {
            lines,
            total_time_ms,
        }
    }

    /// Parse an LRC document.
    ///
    /// Handles the standard `[mm:ss.xx]` timestamps, including several
    /// timestamps sharing one line of text, and skips blank text lines.
    pub fn parse(content: &str, total_time_ms: i64) -> Self {
        let mut lines = Vec::new();
        for raw in content.lines() {
            let timestamps = collect_timestamps(raw);
            if timestamps.is_empty() {
                continue;
            }
            let Some(text_start) = raw.rfind(']') else {
                continue;
            };
            let text = raw[text_start + 1..].trim();
            if text.is_empty() {
                continue;
            }
            for time_ms in timestamps {
                lines.push(LyricLine {
                    time_ms,
                    text: text.to_string(),
                });
            }
        }
        Self::from_lines(lines, total_time_ms)
    }

    /// Read and parse a `.lrc` file; returns `None` when unreadable.
    pub fn from_path(path: &Path, total_time_ms: i64) -> std::io::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Ok(Self::parse(&content, total_time_ms))
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Index of the last line whose timestamp is `<= t`.
    ///
    /// Returns `None` before the first line, matching the Python
    /// `bisect_left - 1` behavior.
    fn index_at(&self, t_ms: i64) -> Option<usize> {
        let count = self.lines.partition_point(|line| line.time_ms <= t_ms);
        count.checked_sub(1)
    }

    /// Percentage toward the next line (or toward the end after the last).
    pub fn progress(&self, t_ms: i64) -> u8 {
        let Some(index) = self.index_at(t_ms) else {
            let first = match self.lines.first() {
                Some(line) if line.time_ms > 0 => line.time_ms,
                _ => return 0,
            };
            return ((t_ms.max(0) * 100) / first).clamp(0, 100) as u8;
        };
        if index + 1 == self.lines.len() {
            let last_time = self.lines[index].time_ms;
            let span = self.total_time_ms - last_time;
            if span <= 0 {
                return 0;
            }
            let elapsed = (t_ms - last_time).max(0);
            return ((elapsed * 100) / span).clamp(0, 100) as u8;
        }
        let current = self.lines[index].time_ms;
        let next = self.lines[index + 1].time_ms;
        let span = next - current;
        if span <= 0 {
            return 0;
        }
        let elapsed = (t_ms - current).max(0);
        ((elapsed * 100) / span).clamp(0, 100) as u8
    }

    /// The lyric window `[index - prev, index + next]` with blanks padded.
    pub fn window(&self, t_ms: i64, prev: usize, next: usize) -> Vec<String> {
        let Some(index) = self.index_at(t_ms) else {
            return vec![String::new(); prev + next + 1];
        };
        let mut out = Vec::with_capacity(prev + next + 1);
        for offset in 0..=(prev + next) {
            let target = index as i64 + offset as i64 - prev as i64;
            if target < 0 || target as usize >= self.lines.len() {
                out.push(String::new());
            } else {
                out.push(self.lines[target as usize].text.clone());
            }
        }
        out
    }

    /// Sample progress and lyrics for the current playback position.
    pub fn sample(&self, t_ms: i64, prev: usize, next: usize) -> LyricSample {
        LyricSample {
            progress: self.progress(t_ms),
            lines: self.window(t_ms, prev, next),
        }
    }
}

/// Parse `[mm:ss.xx]`, `[mm:ss.xxx]`, and `[mm:ss]` stamps on one line.
fn collect_timestamps(line: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            break;
        };
        let inner = &after[..close];
        if let Some(ms) = parse_timestamp(inner) {
            out.push(ms);
        }
        rest = &after[close + 1..];
    }
    out
}

fn parse_timestamp(inner: &str) -> Option<i64> {
    let (minutes, seconds) = inner.split_once(':')?;
    let minutes = minutes.trim().parse::<i64>().ok()?;
    let seconds = seconds.trim();
    let (secs, frac) = match seconds.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (seconds, None),
    };
    let secs = secs.parse::<i64>().ok()?;
    let millis = match frac {
        Some(f) => {
            let digits: String = f.chars().take(3).collect();
            let padded = format!("{digits:0<3}");
            padded.parse::<i64>().ok()?
        }
        None => 0,
    };
    Some(minutes * 60_000 + secs * 1_000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lyrics() -> Lyrics {
        Lyrics::parse(
            "[00:00.00]intro\n[00:10.00]first\n[00:20.50]second\n[00:30.00]third\n",
            40_000,
        )
    }

    #[test]
    fn parses_timestamps_and_text() {
        let lrc = lyrics();
        assert_eq!(lrc.len(), 4);
        assert_eq!(lrc.lines[2].time_ms, 20_500);
        assert_eq!(lrc.lines[2].text, "second");
    }

    #[test]
    fn handles_multiple_stamps_per_line() {
        let lrc = Lyrics::parse("[00:01.00][00:02.00]repeat\n", 10_000);
        assert_eq!(lrc.len(), 2);
        assert_eq!(lrc.lines[0].text, "repeat");
        assert_eq!(lrc.lines[1].time_ms, 2_000);
    }

    #[test]
    fn skips_blank_text() {
        let lrc = Lyrics::parse("[00:01.00]\n[00:02.00]  \n[00:03.00]ok\n", 10_000);
        assert_eq!(lrc.len(), 1);
        assert_eq!(lrc.lines[0].text, "ok");
    }

    #[test]
    fn window_pads_out_of_range() {
        let lrc = lyrics();
        let before = lrc.window(0, 1, 1);
        assert_eq!(before, vec!["", "intro", "first"]);
        let end = lrc.window(35_000, 1, 1);
        assert_eq!(end, vec!["second", "third", ""]);
    }

    #[test]
    fn progress_interpolates_between_lines() {
        let lrc = lyrics();
        assert_eq!(lrc.progress(15_250), 50);
        assert_eq!(lrc.progress(35_000), 50);
        assert_eq!(lrc.progress(0), 0);
    }
}
