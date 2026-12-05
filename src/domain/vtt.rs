/// Convert a WebVTT subtitle document into LRC text.
///
/// Mirrors the original project's `vtt2lrc`: each cue becomes one LRC line,
/// and a blank timestamp is inserted whenever there is a real pause between
/// cues so the lyrics clear themselves.
pub fn vtt_to_lrc(vtt: &str, threshold_ms: i64) -> String {
    let mut out = String::from("[re:vtt2lrc]\n");
    let mut last_end = 23 * 3_600_000 + 59 * 60_000 + 59_000 + 990;

    for chunk in vtt.split("\n\n").skip(1) {
        let chunk = chunk.trim();
        if chunk.is_empty() {
            continue;
        }
        let mut lines = chunk.lines();
        let Some(first) = lines.next() else {
            continue;
        };
        let (timing, text) = if first.contains("-->") {
            (first, lines.collect::<Vec<_>>().join("\n"))
        } else {
            let Some(second) = lines.next() else {
                continue;
            };
            if !second.contains("-->") {
                continue;
            }
            (second, lines.collect::<Vec<_>>().join("\n"))
        };
        let Some((begin, end)) = parse_timing(timing) else {
            continue;
        };
        if begin - last_end > threshold_ms {
            out.push_str(&format!("[{}]\n", format_time(last_end)));
        }
        out.push_str(&format!("[{}] {}\n", format_time(begin), text));
        last_end = end;
    }

    out.push_str(&format!("[{}]\n", format_time(last_end)));
    out
}

/// Parse a `HH:MM:SS.mmm --> HH:MM:SS.mmm` timing line.
fn parse_timing(line: &str) -> Option<(i64, i64)> {
    let mut parts = line.split("-->");
    let begin = parse_time(parts.next()?.trim())?;
    let end = parse_time(parts.next()?.trim())?;
    Some((begin, end))
}

fn parse_time(value: &str) -> Option<i64> {
    let mut parts = value.split(':');
    let hours = parts.next()?.parse::<i64>().ok()?;
    let minutes = parts.next()?.parse::<i64>().ok()?;
    let rest = parts.next()?;
    let (secs, frac) = rest.split_once('.').unwrap_or((rest, "0"));
    let seconds = secs.parse::<i64>().ok()?;
    let millis = {
        let digits: String = frac.chars().take(3).collect();
        format!("{digits:0<3}").parse::<i64>().ok()?
    };
    Some(hours * 3_600_000 + minutes * 60_000 + seconds * 1_000 + millis)
}

fn format_time(time_ms: i64) -> String {
    let minutes = (time_ms / 60_000) % 60;
    let seconds = (time_ms / 1_000) % 60;
    let centis = (time_ms % 1_000) / 10;
    format!("{minutes:02}:{seconds:02}.{centis:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_basic_cues() {
        let vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nhello\n\n00:00:04.000 --> 00:00:06.000\nworld\n";
        let lrc = vtt_to_lrc(vtt, 2_000);
        assert!(lrc.starts_with("[re:vtt2lrc]\n"));
        assert!(lrc.contains("[00:01.00] hello"));
        assert!(lrc.contains("[00:04.00] world"));
    }

    #[test]
    fn handles_indexed_cues() {
        let vtt = "WEBVTT\n\n1\n00:00:01.000 --> 00:00:02.000\nfirst\n\n2\n00:00:05.000 --> 00:00:06.000\nsecond\n";
        let lrc = vtt_to_lrc(vtt, 2_000);
        assert!(lrc.contains("[00:01.00] first"));
        assert!(lrc.contains("[00:05.00] second"));
    }

    #[test]
    fn inserts_gap_marker_for_long_pause() {
        let vtt =
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\na\n\n00:00:10.000 --> 00:00:11.000\nb\n";
        let lrc = vtt_to_lrc(vtt, 2_000);
        assert!(lrc.contains("[00:02.00]\n"));
    }

    #[test]
    fn parses_hours_and_millis() {
        assert_eq!(parse_time("01:02:03.450"), Some(3_723_450));
        assert_eq!(parse_time("00:00:01"), Some(1_000));
    }

    #[test]
    fn parses_empty_document() {
        let lrc = vtt_to_lrc("WEBVTT\n", 2_000);
        assert_eq!(lrc.lines().count(), 2);
    }
}
