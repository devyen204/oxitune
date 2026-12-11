//! Synced lyrics in LRC format.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub time: Duration,
    pub text: String,
}

/// Parsed lyrics, sorted by time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lyrics {
    lines: Vec<LyricLine>,
}

impl Lyrics {
    pub fn lines(&self) -> &[LyricLine] {
        &self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Index of the line playing at `position`, if any.
    pub fn active_line(&self, position: Duration) -> Option<usize> {
        match self.lines.partition_point(|line| line.time <= position) {
            0 => None,
            count => Some(count - 1),
        }
    }
}

/// Parse an LRC document (`[mm:ss.xx]text`, multiple timestamps per line,
/// `[offset:±ms]` supported). Non-timestamp tags such as `[ar:]` are ignored.
pub fn parse_lrc(input: &str) -> Lyrics {
    let mut lines = Vec::new();
    let mut offset_ms: i64 = 0;

    for raw in input.lines() {
        let mut rest = raw.trim();
        let mut times = Vec::new();

        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else {
                break;
            };
            let tag = &stripped[..end];
            rest = &stripped[end + 1..];

            if let Some(value) = tag.strip_prefix("offset:") {
                if let Ok(parsed) = value.trim().parse::<i64>() {
                    offset_ms = parsed;
                }
            } else if let Some(time) = parse_timestamp(tag) {
                times.push(time);
            }
        }

        let text = rest.trim();
        for time in times {
            lines.push(LyricLine {
                time: apply_offset(time, offset_ms),
                text: text.to_owned(),
            });
        }
    }

    lines.sort_by_key(|line| line.time);
    Lyrics { lines }
}

fn apply_offset(time: Duration, offset_ms: i64) -> Duration {
    if offset_ms >= 0 {
        time + Duration::from_millis(offset_ms as u64)
    } else {
        time.saturating_sub(Duration::from_millis(offset_ms.unsigned_abs()))
    }
}

fn parse_timestamp(tag: &str) -> Option<Duration> {
    let (minutes, rest) = tag.split_once(':')?;
    let minutes: u64 = minutes.trim().parse().ok()?;

    let (seconds, fraction) = match rest.split_once(['.', ',']) {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (rest, None),
    };
    let seconds: u64 = seconds.trim().parse().ok()?;

    let millis = match fraction {
        Some(fraction) => {
            let digits: String = fraction
                .chars()
                .filter(char::is_ascii_digit)
                .take(3)
                .collect();
            format!("{digits:0<3}").parse::<u64>().ok()?
        }
        None => 0,
    };

    Some(Duration::from_millis(
        minutes * 60_000 + seconds * 1_000 + millis,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines_and_sorts_them() {
        let lrc = "[00:15.00]Second\n[00:12.50]First\n";
        let lyrics = parse_lrc(lrc);
        assert_eq!(lyrics.lines().len(), 2);
        assert_eq!(lyrics.lines()[0].text, "First");
        assert_eq!(lyrics.lines()[0].time, Duration::from_millis(12_500));
        assert_eq!(lyrics.lines()[1].text, "Second");
    }

    #[test]
    fn expands_multiple_timestamps_per_line() {
        let lyrics = parse_lrc("[00:10.00][00:40.00]Chorus");
        assert_eq!(lyrics.lines().len(), 2);
        assert!(lyrics.lines().iter().all(|line| line.text == "Chorus"));
    }

    #[test]
    fn applies_offset_and_ignores_metadata_tags() {
        let lrc = "[ti:Title]\n[offset:-500]\n[00:10.00]Line";
        let lyrics = parse_lrc(lrc);
        assert_eq!(lyrics.lines().len(), 1);
        assert_eq!(lyrics.lines()[0].time, Duration::from_millis(9_500));
    }

    #[test]
    fn offset_never_goes_negative() {
        let lyrics = parse_lrc("[offset:-5000]\n[00:01.00]Line");
        assert_eq!(lyrics.lines()[0].time, Duration::ZERO);
    }

    #[test]
    fn active_line_follows_position() {
        let lyrics = parse_lrc("[00:10.00]A\n[00:20.00]B\n[00:30.00]C");
        assert_eq!(lyrics.active_line(Duration::from_secs(5)), None);
        assert_eq!(lyrics.active_line(Duration::from_secs(10)), Some(0));
        assert_eq!(lyrics.active_line(Duration::from_secs(25)), Some(1));
        assert_eq!(lyrics.active_line(Duration::from_secs(99)), Some(2));
    }

    #[test]
    fn parses_comma_fractions_and_three_digit_millis() {
        let lyrics = parse_lrc("[01:02,345]Line");
        assert_eq!(lyrics.lines()[0].time, Duration::from_millis(62_345));
    }
}
