//! Log body handling: Docker multiplexed-frame demux, RFC3339 timestamp stripping,
//! grep filtering and the output byte cap.

use regex::Regex;

/// One decoded log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub stream: Stream,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn as_str(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
        }
    }
}

/// Decode a Docker log body into lines.
///
/// Docker's non-TTY log stream is multiplexed: each frame is an 8-byte header
/// (`[stream_type 1|2, 0, 0, 0, size_be_u32]`) followed by `size` payload bytes.
/// When the whole body decodes cleanly to the end we demux it into stdout/stderr;
/// otherwise the body is raw text (TTY container, or a proxy that stripped framing)
/// and every line is stdout.
pub fn decode_body(body: &[u8]) -> Vec<LogLine> {
    match demux(body) {
        Some(frames) => frames
            .into_iter()
            .flat_map(|(stream, payload)| {
                let text = String::from_utf8_lossy(payload).to_string();
                split_lines(&text)
                    .into_iter()
                    .map(move |line| LogLine { stream, text: line })
            })
            .collect(),
        None => {
            let text = String::from_utf8_lossy(body).to_string();
            split_lines(&text)
                .into_iter()
                .map(|line| LogLine {
                    stream: Stream::Stdout,
                    text: line,
                })
                .collect()
        }
    }
}

/// Split a payload into lines, dropping the trailing empty element after a final newline.
fn split_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines
}

/// Try to decode the whole body as multiplexed frames. Returns `None` when the body
/// does not decode cleanly to the end (raw text).
fn demux(body: &[u8]) -> Option<Vec<(Stream, &[u8])>> {
    let mut frames = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        if body.len() - pos < 8 {
            return None;
        }
        let stream_type = body[pos];
        if stream_type != 1 && stream_type != 2 {
            return None;
        }
        if body[pos + 1] != 0 || body[pos + 2] != 0 || body[pos + 3] != 0 {
            return None;
        }
        let size = u32::from_be_bytes([body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]])
            as usize;
        let start = pos + 8;
        let end = start.checked_add(size)?;
        if end > body.len() {
            return None;
        }
        let stream = if stream_type == 2 {
            Stream::Stderr
        } else {
            Stream::Stdout
        };
        frames.push((stream, &body[start..end]));
        pos = end;
    }
    if frames.is_empty() {
        None
    } else {
        Some(frames)
    }
}

/// Strip the RFC3339 timestamp prefix Docker adds with `timestamps=1`
/// (`2026-12-31T09:30:00.123456789Z `) from a line. Lines without one are unchanged.
pub fn strip_timestamp(line: &str) -> &str {
    let bytes = line.as_bytes();
    // Minimum shape: YYYY-MM-DDTHH:MM:SSZ + space = 21 bytes.
    if bytes.len() < 21 {
        return line;
    }
    let digits = |i: usize| bytes[i].is_ascii_digit();
    if !(digits(0)
        && digits(1)
        && digits(2)
        && digits(3)
        && bytes[4] == b'-'
        && digits(5)
        && digits(6)
        && bytes[7] == b'-'
        && digits(8)
        && digits(9)
        && bytes[10] == b'T'
        && digits(11)
        && digits(12)
        && bytes[13] == b':'
        && digits(14)
        && digits(15)
        && bytes[16] == b':'
        && digits(17)
        && digits(18))
    {
        return line;
    }
    let mut i = 19;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return line;
        }
    }
    if i >= bytes.len() || (bytes[i] != b'Z' && bytes[i] != b'z') {
        return line;
    }
    i += 1;
    if i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    &line[i..]
}

/// Build the grep matcher. `pattern` is a regex (≤ 200 chars); `ignore_case` defaults true.
pub fn build_matcher(pattern: &str, ignore_case: bool) -> Result<Regex, String> {
    if pattern.is_empty() {
        return Err("invalid_pattern: pattern must not be empty".to_string());
    }
    if pattern.chars().count() > 200 {
        return Err("invalid_pattern: pattern is longer than 200 characters".to_string());
    }
    let source = if ignore_case {
        format!("(?i){pattern}")
    } else {
        pattern.to_string()
    };
    Regex::new(&source).map_err(|e| format!("invalid_pattern: {e}"))
}

/// Keep the lines that match, preserving order.
pub fn filter_lines(lines: &[LogLine], matcher: &Regex) -> Vec<LogLine> {
    lines
        .iter()
        .filter(|line| matcher.is_match(&line.text))
        .cloned()
        .collect()
}

/// Keep the newest `max_lines` lines (the tail of the slice).
pub fn take_newest(lines: &[LogLine], max_lines: usize) -> Vec<LogLine> {
    if lines.len() <= max_lines {
        return lines.to_vec();
    }
    lines[lines.len() - max_lines..].to_vec()
}

/// Cap the total returned line text at `max_bytes`, keeping the newest lines.
/// Returns the kept lines and whether anything was dropped.
pub fn cap_bytes(lines: &[LogLine], max_bytes: usize) -> (Vec<LogLine>, bool) {
    let mut total = 0usize;
    let mut keep_from = lines.len();
    for (idx, line) in lines.iter().enumerate().rev() {
        let cost = line.text.len() + 1;
        if total + cost > max_bytes {
            break;
        }
        total += cost;
        keep_from = idx;
    }
    let truncated = keep_from > 0;
    (lines[keep_from..].to_vec(), truncated)
}

/// Clamp a requested line count to `1..=max_lines_hard`.
pub fn clamp_lines(requested: Option<u64>, default: u64, max_lines_hard: u64) -> u64 {
    let hard = max_lines_hard.max(1);
    requested.unwrap_or(default).clamp(1, hard)
}

/// Clamp `since_seconds` to `0..=86400` (0 means "omit `since`").
pub fn clamp_since(requested: Option<u64>, default: u64) -> u64 {
    requested.unwrap_or(default).min(86_400)
}

/// Compute the `since` unix timestamp for a window, or `None` when the window is 0.
pub fn since_unix(now: i64, since_seconds: u64) -> Option<i64> {
    if since_seconds == 0 {
        None
    } else {
        Some(now - since_seconds as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(stream_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![stream_type, 0, 0, 0];
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn demuxes_stdout_and_stderr_frames() {
        let mut body = frame(1, b"hello\n");
        body.extend(frame(2, b"oops\n"));
        let lines = decode_body(&body);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].stream, Stream::Stdout);
        assert_eq!(lines[0].text, "hello");
        assert_eq!(lines[1].stream, Stream::Stderr);
        assert_eq!(lines[1].text, "oops");
    }

    #[test]
    fn demuxes_interleaved_frames_in_order() {
        let mut body = frame(1, b"a\n");
        body.extend(frame(2, b"b\n"));
        body.extend(frame(1, b"c\n"));
        body.extend(frame(2, b"d\n"));
        let lines = decode_body(&body);
        let got: Vec<(Stream, &str)> = lines.iter().map(|l| (l.stream, l.text.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (Stream::Stdout, "a"),
                (Stream::Stderr, "b"),
                (Stream::Stdout, "c"),
                (Stream::Stderr, "d"),
            ]
        );
    }

    #[test]
    fn partial_trailing_frame_falls_back_to_raw_text() {
        let mut body = frame(1, b"hello\n");
        body.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 9]); // header claims 9 bytes, none follow
        let lines = decode_body(&body);
        assert!(lines.iter().all(|l| l.stream == Stream::Stdout));
        assert!(lines[0].text.contains("hello"));
    }

    #[test]
    fn raw_text_is_detected_as_stdout() {
        let lines = decode_body(b"plain line one\nplain line two\n");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "plain line one");
        assert_eq!(lines[1].text, "plain line two");
        assert!(lines.iter().all(|l| l.stream == Stream::Stdout));
    }

    #[test]
    fn empty_body_is_no_lines() {
        assert!(decode_body(b"").is_empty());
    }

    #[test]
    fn strips_rfc3339_timestamp_prefix() {
        assert_eq!(
            strip_timestamp("2026-12-31T09:30:00.123456789Z hello world"),
            "hello world"
        );
        assert_eq!(strip_timestamp("2026-12-31T09:30:00Z hello"), "hello");
        assert_eq!(strip_timestamp("no timestamp here"), "no timestamp here");
        assert_eq!(strip_timestamp("2026-12-31T09:30:00.123Z"), "");
        assert_eq!(
            strip_timestamp("2026-12-31 09:30:00 not rfc"),
            "2026-12-31 09:30:00 not rfc"
        );
    }

    #[test]
    fn grep_filters_and_honours_ignore_case() {
        let lines = vec![
            LogLine {
                stream: Stream::Stdout,
                text: "INFO started".into(),
            },
            LogLine {
                stream: Stream::Stderr,
                text: "ERROR boom".into(),
            },
            LogLine {
                stream: Stream::Stdout,
                text: "error again".into(),
            },
        ];
        let insensitive = build_matcher("error", true).unwrap();
        assert_eq!(filter_lines(&lines, &insensitive).len(), 2);
        let sensitive = build_matcher("error", false).unwrap();
        assert_eq!(filter_lines(&lines, &sensitive).len(), 1);
    }

    #[test]
    fn invalid_pattern_is_reported() {
        assert!(build_matcher("(", true)
            .unwrap_err()
            .starts_with("invalid_pattern"));
        assert!(build_matcher("", true)
            .unwrap_err()
            .starts_with("invalid_pattern"));
        let long = "a".repeat(201);
        assert!(build_matcher(&long, true)
            .unwrap_err()
            .starts_with("invalid_pattern"));
        assert!(build_matcher(&"a".repeat(200), true).is_ok());
    }

    #[test]
    fn byte_cap_keeps_newest_lines_and_flags_truncation() {
        let lines: Vec<LogLine> = (0..5)
            .map(|i| LogLine {
                stream: Stream::Stdout,
                text: format!("line-{i}"),
            })
            .collect();
        // Each line costs 7 bytes (6 chars + newline); 3 lines fit in 21 bytes.
        let (kept, truncated) = cap_bytes(&lines, 21);
        assert!(truncated);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].text, "line-2");
        assert_eq!(kept[2].text, "line-4");

        let (all, truncated) = cap_bytes(&lines, 1024);
        assert!(!truncated);
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn take_newest_keeps_the_tail() {
        let lines: Vec<LogLine> = (0..5)
            .map(|i| LogLine {
                stream: Stream::Stdout,
                text: format!("l{i}"),
            })
            .collect();
        let newest = take_newest(&lines, 2);
        assert_eq!(newest.len(), 2);
        assert_eq!(newest[0].text, "l3");
        assert_eq!(newest[1].text, "l4");
    }

    #[test]
    fn lines_are_clamped_to_the_hard_cap() {
        assert_eq!(clamp_lines(None, 200, 2000), 200);
        assert_eq!(clamp_lines(Some(0), 200, 2000), 1);
        assert_eq!(clamp_lines(Some(5000), 200, 2000), 2000);
        assert_eq!(clamp_lines(Some(50), 200, 2000), 50);
    }

    #[test]
    fn since_is_clamped_and_computed() {
        assert_eq!(clamp_since(None, 3600), 3600);
        assert_eq!(clamp_since(Some(0), 3600), 0);
        assert_eq!(clamp_since(Some(999_999), 3600), 86_400);
        assert_eq!(since_unix(1_000_000, 0), None);
        assert_eq!(since_unix(1_000_000, 60), Some(999_940));
    }
}
