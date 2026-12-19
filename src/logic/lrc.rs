//! LRC lyrics parsing and time-sync lookup.

#[derive(Debug, Clone, PartialEq)]
pub struct LrcLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedLyrics {
    /// Lines with timestamps, sorted by time.
    Synced(Vec<LrcLine>),
    /// No timestamps at all: the text as it is.
    Plain(Vec<String>),
}

impl ParsedLyrics {
    pub fn is_synced(&self) -> bool {
        matches!(self, ParsedLyrics::Synced(_))
    }
}

/// `open` + `mm:ss`, `mm:ss.xx` or `mm:ss:xx` + `close` at the start of `s`:
/// 1–3 digits of minutes, 1–2 of seconds, up to 3 of fraction. Returns the
/// time and the rest of the string.
fn parse_time_tag(s: &str, open: char, close: char) -> Option<(f64, &str)> {
    fn digits(s: &str, max: usize) -> Option<(&str, &str)> {
        let len = s.bytes().take(max).take_while(u8::is_ascii_digit).count();
        (len > 0).then(|| s.split_at(len))
    }
    let s = s.strip_prefix(open)?;
    let (min, s) = digits(s, 3)?;
    let s = s.strip_prefix(':')?;
    let (sec, s) = digits(s, 2)?;
    let mut time = min.parse::<f64>().ok()? * 60.0 + sec.parse::<f64>().ok()?;
    let mut rest = s;
    if let Some(after) = s.strip_prefix(['.', ':'])
        && let Some((frac, after)) = digits(after, 3)
    {
        time += frac.parse::<f64>().ok()? / 10f64.powi(i32::try_from(frac.len()).ok()?);
        rest = after;
    }
    Some((time, rest.strip_prefix(close)?))
}

/// `[offset:+123]`, any case, as the whole line.
fn parse_offset_tag(line: &str) -> Option<i64> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (name, value) = inner.split_once(':')?;
    if !name.eq_ignore_ascii_case("offset") {
        return None;
    }
    let value = value.trim();
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Remove enhanced-LRC per-word tags like `<00:12.34>` — stripped, not interpreted.
fn strip_word_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        if let Some((_, after)) = parse_time_tag(&rest[open..], '<', '>') {
            rest = after;
        } else {
            out.push('<');
            rest = &rest[open + 1..];
        }
    }
    out.push_str(rest);
    out
}

/// Parse raw lyrics text (sidecar `.lrc` or embedded tag). Synced lines
/// sorted by time when any timestamp exists, plain lines when none do,
/// `None` for blank input.
pub fn parse_lyrics(raw: &str) -> Option<ParsedLyrics> {
    if raw.trim().is_empty() {
        return None;
    }

    let mut offset_ms: i64 = 0;
    let mut timed: Vec<LrcLine> = Vec::new();

    // A UTF-8 file may open with a byte-order mark, which `trim` leaves in place.
    for raw_line in raw.trim_start_matches('\u{feff}').lines() {
        let line = raw_line.trim();

        if let Some(offset) = parse_offset_tag(line) {
            offset_ms = offset;
            continue;
        }

        // One or more time tags at the start of the line: the same text is
        // sung at each of them.
        let mut stamps = Vec::new();
        let mut rest = line;
        while let Some((time, after)) = parse_time_tag(rest, '[', ']') {
            stamps.push(time);
            rest = after.trim_start();
        }
        if stamps.is_empty() {
            continue;
        }

        let text = strip_word_tags(rest)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        timed.extend(stamps.into_iter().map(|time_secs| LrcLine {
            time_secs,
            text: text.clone(),
        }));
    }

    if timed.is_empty() {
        let lines = raw.lines().map(|l| l.trim_end().to_string()).collect();
        return Some(ParsedLyrics::Plain(lines));
    }

    // A positive offset means the lyrics appear earlier (Lyricsify convention).
    let shift = offset_ms as f64 / 1000.0;
    for line in &mut timed {
        line.time_secs = (line.time_secs - shift).max(0.0);
    }
    timed.sort_by(|a, b| a.time_secs.total_cmp(&b.time_secs));
    Some(ParsedLyrics::Synced(timed))
}

/// Index of the line being sung at `position_secs`: the last line whose
/// timestamp is at or before it. `None` before the first line.
pub fn current_line_index(lines: &[LrcLine], position_secs: f64) -> Option<usize> {
    lines
        .partition_point(|line| line.time_secs <= position_secs)
        .checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synced(raw: &str) -> Vec<(f64, String)> {
        match parse_lyrics(raw) {
            Some(ParsedLyrics::Synced(lines)) => {
                lines.into_iter().map(|l| (l.time_secs, l.text)).collect()
            }
            other => panic!("expected synced lyrics, got {other:?}"),
        }
    }

    #[test]
    fn a_leading_byte_order_mark_does_not_hide_the_first_line() {
        let lines = synced("\u{feff}[00:01.00]first\n[00:02.00]second");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], (1.0, "first".to_owned()));
    }

    #[test]
    fn blank_input_is_none() {
        assert_eq!(parse_lyrics(""), None);
        assert_eq!(parse_lyrics("  \n \t"), None);
    }

    #[test]
    fn text_without_timestamps_is_plain() {
        assert_eq!(
            parse_lyrics("first line  \nsecond\r\n"),
            Some(ParsedLyrics::Plain(vec![
                "first line".into(),
                "second".into()
            ]))
        );
    }

    #[test]
    fn parses_the_three_fraction_styles() {
        assert_eq!(
            synced("[00:01]a\n[00:02.5]b\n[00:03.25]c\n[01:04:500]d"),
            vec![
                (1.0, "a".to_string()),
                (2.5, "b".to_string()),
                (3.25, "c".to_string()),
                (64.5, "d".to_string()),
            ]
        );
    }

    #[test]
    fn sorts_by_time_and_skips_untimed_lines() {
        assert_eq!(
            synced("[ar:Someone]\n[00:10]late\nno tag here\n[00:05]early"),
            vec![(5.0, "early".to_string()), (10.0, "late".to_string())]
        );
    }

    #[test]
    fn several_tags_repeat_the_line() {
        assert_eq!(
            synced("[00:01][00:09] chorus"),
            vec![(1.0, "chorus".to_string()), (9.0, "chorus".to_string())]
        );
    }

    #[test]
    fn strips_word_tags_and_collapses_spaces() {
        assert_eq!(
            synced("[00:01] <00:01.00>one   <00:01.50>two a<b"),
            vec![(1.0, "one two a<b".to_string())]
        );
    }

    #[test]
    fn empty_text_lines_are_kept() {
        assert_eq!(
            synced("[00:01]\n[00:02]x"),
            vec![(1.0, String::new()), (2.0, "x".to_string())]
        );
    }

    #[test]
    fn offset_shifts_and_clamps_at_zero() {
        assert_eq!(
            synced("[offset: +1500]\n[00:01]a\n[00:05]b"),
            vec![(0.0, "a".to_string()), (3.5, "b".to_string())]
        );
        assert_eq!(
            synced("[OFFSET:-500]\n[00:01]a"),
            vec![(1.5, "a".to_string())]
        );
    }

    #[test]
    fn current_line_lookup() {
        let lines: Vec<LrcLine> = [1.0, 5.0, 9.0]
            .iter()
            .map(|&time_secs| LrcLine {
                time_secs,
                text: String::new(),
            })
            .collect();
        assert_eq!(current_line_index(&lines, 0.5), None);
        assert_eq!(current_line_index(&lines, 1.0), Some(0));
        assert_eq!(current_line_index(&lines, 8.9), Some(1));
        assert_eq!(current_line_index(&lines, 100.0), Some(2));
        assert_eq!(current_line_index(&[], 3.0), None);
    }
}
