use base64::Engine;

const MAX_OSC_PAYLOAD_LEN: usize = 8192;
const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    PromptStart,
    PromptReady,
    CommandStart,
    CommandEnd { exit_code: Option<i32> },
    Cwd(String),
    CommandLine(String),
    NativeOscIntegration,
}

#[derive(Debug)]
enum State {
    Ground,
    Esc,
    OscPayload(Vec<u8>),
    OscEsc(Vec<u8>),
}

/// Streaming byte-wise scanner for OSC 133, 7, and 6973 sequences.
#[derive(Debug)]
pub struct OscScanner {
    state: State,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl OscScanner {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<OscEvent> {
        let mut events = Vec::new();
        for &byte in chunk {
            let state = std::mem::replace(&mut self.state, State::Ground);
            self.state = match state {
                State::Ground => {
                    if byte == ESC {
                        State::Esc
                    } else {
                        State::Ground
                    }
                }
                State::Esc => match byte {
                    b']' => State::OscPayload(Vec::new()),
                    ESC => State::Esc,
                    _ => State::Ground,
                },
                State::OscPayload(mut buf) => match byte {
                    BEL => {
                        if let Some(event) = parse_osc(&buf) {
                            events.push(event);
                        }
                        State::Ground
                    }
                    ESC => State::OscEsc(buf),
                    _ if buf.len() >= MAX_OSC_PAYLOAD_LEN => State::Ground,
                    b => {
                        buf.push(b);
                        State::OscPayload(buf)
                    }
                },
                State::OscEsc(buf) => match byte {
                    b'\\' => {
                        if let Some(event) = parse_osc(&buf) {
                            events.push(event);
                        }
                        State::Ground
                    }
                    b']' => State::OscPayload(Vec::new()),
                    ESC => State::OscEsc(buf),
                    _ => State::Ground,
                },
            };
        }
        events
    }
}

fn parse_osc(raw: &[u8]) -> Option<OscEvent> {
    let text = String::from_utf8_lossy(raw);
    let (code, rest) = text.split_once(';')?;
    match code {
        "133" => parse_osc133(rest),
        "7" => parse_osc7_path(rest).map(OscEvent::Cwd),
        "6973" => parse_osc6973(rest),
        _ => None,
    }
}

fn parse_osc133(rest: &str) -> Option<OscEvent> {
    let mut parts = rest.split(';');
    match parts.next()? {
        "A" => Some(OscEvent::PromptStart),
        "B" => Some(OscEvent::PromptReady),
        "C" => Some(OscEvent::CommandStart),
        "D" => {
            let exit_code = parts.next().and_then(|s| s.parse::<i32>().ok());
            Some(OscEvent::CommandEnd { exit_code })
        }
        _ => None,
    }
}

fn parse_osc6973(rest: &str) -> Option<OscEvent> {
    if rest == "clink;1" {
        return Some(OscEvent::NativeOscIntegration);
    }
    if let Some(raw_cwd) = rest.strip_prefix("cwd;") {
        let safe = crate::fs_browse::validate_safe_local_path(raw_cwd).ok()?;
        return Some(OscEvent::Cwd(safe.to_owned()));
    }
    let encoded = rest.strip_prefix("cmd;")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let cmd = String::from_utf8(bytes).ok()?;
    if cmd.is_empty() {
        None
    } else {
        Some(OscEvent::CommandLine(cmd))
    }
}

/// Parses an OSC 7 `file://<host>/<path>` payload into a local directory path.
pub fn parse_osc7_path(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 7 || !bytes[..7].eq_ignore_ascii_case(b"file://") {
        return None;
    }
    let after_scheme = &raw[7..];
    let path_start = after_scheme.find('/')?;
    let encoded_path = &after_scheme[path_start..];
    let decoded_bytes = percent_decode_bytes(encoded_path);
    let decoded = String::from_utf8_lossy(&decoded_bytes);
    let path = strip_windows_drive_leading_slash(&decoded);
    if path.is_empty() {
        return None;
    }
    let safe = crate::fs_browse::validate_safe_local_path(path).ok()?;
    Some(safe.to_owned())
}

fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(decoded) = decode_percent_triple(bytes, i) {
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn decode_percent_triple(bytes: &[u8], idx: usize) -> Option<u8> {
    if bytes.get(idx) != Some(&b'%') {
        return None;
    }
    let hi = hex_val(*bytes.get(idx + 1)?)?;
    let lo = hex_val(*bytes.get(idx + 2)?)?;
    Some((hi << 4) | lo)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn strip_windows_drive_leading_slash(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        &path[1..]
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_byte_by_byte(bytes: &[u8]) -> Vec<OscEvent> {
        let mut scanner = OscScanner::new();
        let mut events = Vec::new();
        for b in bytes {
            events.extend(scanner.feed(std::slice::from_ref(b)));
        }
        events
    }

    #[test]
    fn parses_osc133_with_bel_and_st() {
        let cases: &[(&[u8], OscEvent)] = &[
            (b"\x1b]133;A\x07", OscEvent::PromptStart),
            (b"\x1b]133;A\x1b\\", OscEvent::PromptStart),
            (b"\x1b]133;A;aid=7\x07", OscEvent::PromptStart),
            (b"\x1b]133;B\x07", OscEvent::PromptReady),
            (b"\x1b]133;B\x1b\\", OscEvent::PromptReady),
            (b"\x1b]133;C\x07", OscEvent::CommandStart),
            (b"\x1b]133;C\x1b\\", OscEvent::CommandStart),
            (b"\x1b]133;D;0\x07", OscEvent::CommandEnd { exit_code: Some(0) }),
            (b"\x1b]133;D;0\x1b\\", OscEvent::CommandEnd { exit_code: Some(0) }),
            (b"\x1b]133;D;101\x07", OscEvent::CommandEnd { exit_code: Some(101) }),
            (b"\x1b]133;D;101\x1b\\", OscEvent::CommandEnd { exit_code: Some(101) }),
            (b"\x1b]133;D\x07", OscEvent::CommandEnd { exit_code: None }),
            (b"\x1b]133;D\x1b\\", OscEvent::CommandEnd { exit_code: None }),
            (
                b"\x1b]133;D;0;aid=42\x1b\\",
                OscEvent::CommandEnd { exit_code: Some(0) },
            ),
            (
                b"\x1b]133;D;0;aid=42\x07",
                OscEvent::CommandEnd { exit_code: Some(0) },
            ),
        ];

        for (seq, expected) in cases {
            let mut scanner = OscScanner::default();
            assert_eq!(scanner.feed(seq), vec![expected.clone()]);
            assert_eq!(feed_byte_by_byte(seq), vec![expected.clone()]);
        }
    }

    #[test]
    fn parses_osc7_paths() {
        assert_eq!(
            parse_osc7_path(r"file:///C:\Users\poa\My Docs"),
            Some(r"C:\Users\poa\My Docs".to_string())
        );
        assert_eq!(
            parse_osc7_path("file://DESKTOP/C:/%E4%B8%AD%E6%96%87/a%20b"),
            Some("C:/中文/a b".to_string())
        );
        assert_eq!(
            parse_osc7_path("file://host/home/user/proj"),
            Some("/home/user/proj".to_string())
        );
        assert_eq!(parse_osc7_path("http://example.com/a"), None);

        // Regression (#2): reject UNC / ADS / device paths encoded in OSC 7.
        assert_eq!(parse_osc7_path("file:////attacker/share"), None);
        assert_eq!(parse_osc7_path("file:///%5C%5Cattacker%5Cshare"), None);
        assert_eq!(parse_osc7_path("file:///C:/a:ads"), None);
        assert_eq!(parse_osc7_path(r"file:///\??\C:\Windows"), None);
        assert_eq!(
            parse_osc7_path("file:///C:/bad%2G/dir"),
            Some("C:/bad%2G/dir".to_string())
        );
        assert_eq!(parse_osc7_path(""), None);
        assert_eq!(
            parse_osc7_path("FILE:///D:/Work/Space Dir"),
            Some("D:/Work/Space Dir".to_string())
        );
        assert_eq!(parse_osc7_path("file://onlyhost"), None);

        let stream = concat!(
            "\x1b]7;file:///C:\\Users\\poa\\My Docs\x07",
            "\x1b]7;file://DESKTOP/C:/%E4%B8%AD%E6%96%87/a%20b\x1b\\",
            "\x1b]7;file://host/home/user/proj\x07",
            "\x1b]7;http://example.com/a\x07",
            "\x1b]7;file:///C:/bad%2G/dir\x1b\\",
        )
        .as_bytes();
        let expected = vec![
            OscEvent::Cwd(r"C:\Users\poa\My Docs".to_string()),
            OscEvent::Cwd("C:/中文/a b".to_string()),
            OscEvent::Cwd("/home/user/proj".to_string()),
            OscEvent::Cwd("C:/bad%2G/dir".to_string()),
        ];

        let mut scanner = OscScanner::new();
        assert_eq!(scanner.feed(stream), expected);
        assert_eq!(feed_byte_by_byte(stream), expected);
    }

    #[test]
    fn parses_osc6973_command_line_and_ignores_invalid() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("echo 你好 && dir");
        let invalid_utf8 = base64::engine::general_purpose::STANDARD.encode([0xff, 0xfe]);
        let stream = format!(
            "\x1b]6973;cmd;{encoded}\x1b\\\x1b]6973;cmd;!!!invalid!!!\x07\x1b]6973;cmd;{invalid_utf8}\x07\x1b]6973;cmd;\x07"
        );
        let expected = vec![OscEvent::CommandLine("echo 你好 && dir".to_string())];

        let mut scanner = OscScanner::new();
        assert_eq!(scanner.feed(stream.as_bytes()), expected);
        assert_eq!(feed_byte_by_byte(stream.as_bytes()), expected);

        // Regression (#17): OSC 6973 cwd preserves literal %20 without percent-decoding.
        let raw_cwd_seq = b"\x1b]6973;cwd;C:\\work\\100%20done\x07";
        assert_eq!(
            scanner.feed(raw_cwd_seq),
            vec![OscEvent::Cwd(r"C:\work\100%20done".to_string())]
        );
        assert!(scanner.feed(b"\x1b]6973;cwd;\\\\evil\\share\x07").is_empty());
        assert_eq!(
            parse_osc7_path("file:///C:/work/100%2520done"),
            Some("C:/work/100%20done".to_string())
        );

        let clink_bel = b"\x1b]6973;clink;1\x07";
        let clink_st = b"\x1b]6973;clink;1\x1b\\";
        assert_eq!(scanner.feed(clink_bel), vec![OscEvent::NativeOscIntegration]);
        assert_eq!(feed_byte_by_byte(clink_st), vec![OscEvent::NativeOscIntegration]);
    }

    #[test]
    fn resets_safely_on_oversized_osc() {
        let mut stream = Vec::with_capacity(9050);
        stream.extend_from_slice(b"\x1b]0;");
        stream.resize(stream.len() + 9000, b'a');
        stream.extend_from_slice(b"\x1b]133;A\x07");

        let mut scanner = OscScanner::new();
        assert_eq!(scanner.feed(&stream), vec![OscEvent::PromptStart]);
        assert_eq!(feed_byte_by_byte(&stream), vec![OscEvent::PromptStart]);
    }

    #[test]
    fn ignores_unrelated_osc_and_preserves_order_in_mixed_stream() {
        let input = b"hello \x1b]0;Window Title\x07world\x1b]8;;https://example.com\x1b\\link\x1b]133;A\x1b\\> \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\x1b]133;D;0\x1b\\";
        let snapshot = input.to_vec();
        let expected = vec![
            OscEvent::PromptStart,
            OscEvent::PromptReady,
            OscEvent::CommandStart,
            OscEvent::CommandEnd { exit_code: Some(0) },
        ];

        let mut scanner = OscScanner::new();
        assert_eq!(scanner.feed(input), expected);
        assert_eq!(input.as_slice(), snapshot.as_slice());
        assert_eq!(feed_byte_by_byte(input), expected);
    }

    #[test]
    fn recovers_from_malformed_aborted_osc() {
        let aborted_with_esc_x = b"\x1b]133;A\x1bxtrailing\x1b]133;B\x07";
        let restarted_with_esc_bracket = b"\x1b]133;A\x1b]133;B\x07";
        let doubled_esc_restart = b"\x1b]133;A\x1b\x1b]133;B\x07";

        for stream in [
            aborted_with_esc_x.as_slice(),
            restarted_with_esc_bracket.as_slice(),
            doubled_esc_restart.as_slice(),
        ] {
            let mut scanner = OscScanner::new();
            assert_eq!(scanner.feed(stream), vec![OscEvent::PromptReady]);
            assert_eq!(feed_byte_by_byte(stream), vec![OscEvent::PromptReady]);
        }
    }
}
