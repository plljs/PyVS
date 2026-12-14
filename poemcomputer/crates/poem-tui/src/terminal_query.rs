//! 终端查询与响应协议。
//!
//! 对齐旧 Ink `parse-keypress.ts` / `terminal-querier.ts` 中的终端响应
//! 解析与 query builder。这里先提供纯协议层，后续 raw stdin tokenizer
//! 或运行时 querier 可以直接复用这些类型。

/// XTVERSION 请求：`CSI > 0 q`。
pub const XTVERSION_QUERY: &str = "\x1b[>0q";
/// DA1 sentinel 请求：`CSI c`。
pub const DA1_QUERY: &str = "\x1b[c";

/// DECRPM status values, response to DECRQM.
pub const DECRPM_NOT_RECOGNIZED: u16 = 0;
pub const DECRPM_SET: u16 = 1;
pub const DECRPM_RESET: u16 = 2;
pub const DECRPM_PERMANENTLY_SET: u16 = 3;
pub const DECRPM_PERMANENTLY_RESET: u16 = 4;

/// 从终端输入流中解析出来的自动响应，不是用户按键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalResponse {
    /// DECRPM: `CSI ? mode ; status $ y`。
    Decrpm { mode: u16, status: u16 },
    /// DA1: `CSI ? params c`。
    Da1 { params: Vec<u16> },
    /// DA2: `CSI > params c`。
    Da2 { params: Vec<u16> },
    /// Kitty keyboard protocol flags: `CSI ? flags u`。
    KittyKeyboard { flags: u16 },
    /// DECXCPR cursor position: `CSI ? row ; col R`。
    CursorPosition { row: u16, col: u16 },
    /// OSC response: `OSC code ; data (BEL|ST)`。
    Osc { code: u16, data: String },
    /// XTVERSION: `DCS > | name (BEL|ST)`。
    Xtversion { name: String },
}

/// 终端查询的期望响应类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalQueryExpectation {
    Decrpm { mode: u16 },
    Da1,
    Da2,
    KittyKeyboard,
    CursorPosition,
    Osc { code: u16 },
    Xtversion,
}

/// 出站 query：请求序列 + 期望响应 matcher。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalQuery {
    pub request: String,
    pub expectation: TerminalQueryExpectation,
}

/// `TerminalQuerierState::on_response()` 的 resolution 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalQueryResolution {
    Matched { id: u64, response: TerminalResponse },
    Unsupported { id: u64 },
    Flushed { id: u64 },
}

/// 旧 `TerminalQuerier` 的纯状态机版本。
///
/// 旧实现把 query 写到 stdout，并在 stdin response 到达时 resolve Promise。
/// 这里只维护 pending queue 和 resolution 结果，运行时可自行负责写入返回的
/// request 字符串。
#[derive(Debug, Default)]
pub struct TerminalQuerierState {
    queue: Vec<PendingTerminalQuery>,
    next_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingTerminalQuery {
    Query {
        id: u64,
        expectation: TerminalQueryExpectation,
    },
    Sentinel {
        id: u64,
    },
}

impl TerminalQuerierState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue 一个 query，返回可写到 stdout 的 request 序列。
    pub fn send(&mut self, query: TerminalQuery) -> (u64, String) {
        let id = self.next_id();
        self.queue.push(PendingTerminalQuery::Query {
            id,
            expectation: query.expectation,
        });
        (id, query.request)
    }

    /// Queue DA1 sentinel。DA1 到达时，sentinel 之前未匹配的 query
    /// resolve 为 unsupported。
    pub fn flush(&mut self) -> (u64, &'static str) {
        let id = self.next_id();
        self.queue.push(PendingTerminalQuery::Sentinel { id });
        (id, DA1_QUERY)
    }

    /// Dispatch 一个已解析 terminal response，返回本次触发的 resolutions。
    pub fn on_response(&mut self, response: TerminalResponse) -> Vec<TerminalQueryResolution> {
        if let Some(index) = self.queue.iter().position(|pending| match pending {
            PendingTerminalQuery::Query { expectation, .. } => expectation.matches(&response),
            PendingTerminalQuery::Sentinel { .. } => false,
        }) {
            let pending = self.queue.remove(index);
            if let PendingTerminalQuery::Query { id, .. } = pending {
                return vec![TerminalQueryResolution::Matched { id, response }];
            }
        }

        if matches!(response, TerminalResponse::Da1 { .. })
            && let Some(index) = self
                .queue
                .iter()
                .position(|pending| matches!(pending, PendingTerminalQuery::Sentinel { .. }))
        {
            let drained: Vec<_> = self.queue.drain(0..=index).collect();
            return drained
                .into_iter()
                .map(|pending| match pending {
                    PendingTerminalQuery::Query { id, .. } => {
                        TerminalQueryResolution::Unsupported { id }
                    }
                    PendingTerminalQuery::Sentinel { id } => {
                        TerminalQueryResolution::Flushed { id }
                    }
                })
                .collect();
        }

        Vec::new()
    }

    pub fn pending_len(&self) -> usize {
        self.queue.len()
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

impl TerminalQueryExpectation {
    fn matches(&self, response: &TerminalResponse) -> bool {
        match (self, response) {
            (
                TerminalQueryExpectation::Decrpm { mode: expected },
                TerminalResponse::Decrpm { mode, .. },
            ) => expected == mode,
            (TerminalQueryExpectation::Da1, TerminalResponse::Da1 { .. }) => true,
            (TerminalQueryExpectation::Da2, TerminalResponse::Da2 { .. }) => true,
            (TerminalQueryExpectation::KittyKeyboard, TerminalResponse::KittyKeyboard { .. }) => {
                true
            }
            (TerminalQueryExpectation::CursorPosition, TerminalResponse::CursorPosition { .. }) => {
                true
            }
            (
                TerminalQueryExpectation::Osc { code: expected },
                TerminalResponse::Osc { code, .. },
            ) => expected == code,
            (TerminalQueryExpectation::Xtversion, TerminalResponse::Xtversion { .. }) => true,
            _ => false,
        }
    }
}

/// 解析一个完整的终端响应序列。
///
/// 返回 `None` 表示该序列不是旧 TS 识别的自动 terminal response，
/// 应继续按普通 key/mouse token 处理。
pub fn parse_terminal_response(sequence: &str) -> Option<TerminalResponse> {
    if let Some(body) = sequence
        .strip_prefix("\x1b[?")
        .and_then(|s| s.strip_suffix("$y"))
    {
        let (mode, status) = split_pair(body, ';')?;
        return Some(TerminalResponse::Decrpm {
            mode: parse_u16(mode)?,
            status: parse_u16(status)?,
        });
    }

    if let Some(body) = sequence
        .strip_prefix("\x1b[?")
        .and_then(|s| s.strip_suffix('c'))
    {
        return Some(TerminalResponse::Da1 {
            params: split_numeric_params(body)?,
        });
    }

    if let Some(body) = sequence
        .strip_prefix("\x1b[>")
        .and_then(|s| s.strip_suffix('c'))
    {
        return Some(TerminalResponse::Da2 {
            params: split_numeric_params(body)?,
        });
    }

    if let Some(body) = sequence
        .strip_prefix("\x1b[?")
        .and_then(|s| s.strip_suffix('u'))
    {
        return Some(TerminalResponse::KittyKeyboard {
            flags: parse_u16(body)?,
        });
    }

    if let Some(body) = sequence
        .strip_prefix("\x1b[?")
        .and_then(|s| s.strip_suffix('R'))
    {
        let (row, col) = split_pair(body, ';')?;
        return Some(TerminalResponse::CursorPosition {
            row: parse_u16(row)?,
            col: parse_u16(col)?,
        });
    }

    if let Some(body) = strip_osc_response(sequence) {
        let (code, data) = split_pair(body, ';')?;
        return Some(TerminalResponse::Osc {
            code: parse_u16(code)?,
            data: data.to_string(),
        });
    }

    if let Some(name) = strip_xtversion_response(sequence) {
        return Some(TerminalResponse::Xtversion {
            name: name.to_string(),
        });
    }

    None
}

/// DECRQM query: `CSI ? mode $ p`。
pub fn decrqm_query(mode: u16) -> String {
    format!("\x1b[?{mode}$p")
}

pub fn decrqm(mode: u16) -> TerminalQuery {
    TerminalQuery {
        request: decrqm_query(mode),
        expectation: TerminalQueryExpectation::Decrpm { mode },
    }
}

/// DA2 query: `CSI > c`。
pub fn da2_query() -> &'static str {
    "\x1b[>c"
}

pub fn da1() -> TerminalQuery {
    TerminalQuery {
        request: DA1_QUERY.to_string(),
        expectation: TerminalQueryExpectation::Da1,
    }
}

pub fn da2() -> TerminalQuery {
    TerminalQuery {
        request: da2_query().to_string(),
        expectation: TerminalQueryExpectation::Da2,
    }
}

/// Kitty keyboard flags query: `CSI ? u`。
pub fn kitty_keyboard_query() -> &'static str {
    "\x1b[?u"
}

pub fn kitty_keyboard() -> TerminalQuery {
    TerminalQuery {
        request: kitty_keyboard_query().to_string(),
        expectation: TerminalQueryExpectation::KittyKeyboard,
    }
}

/// DECXCPR query: `CSI ? 6 n`。
pub fn cursor_position_query() -> &'static str {
    "\x1b[?6n"
}

pub fn cursor_position() -> TerminalQuery {
    TerminalQuery {
        request: cursor_position_query().to_string(),
        expectation: TerminalQueryExpectation::CursorPosition,
    }
}

/// OSC color query, e.g. code 11 for background: `OSC code ; ? ST`。
pub fn osc_color_query(code: u16) -> String {
    format!("\x1b]{code};?\x1b\\")
}

pub fn osc_color(code: u16) -> TerminalQuery {
    TerminalQuery {
        request: osc_color_query(code),
        expectation: TerminalQueryExpectation::Osc { code },
    }
}

pub fn xtversion() -> TerminalQuery {
    TerminalQuery {
        request: XTVERSION_QUERY.to_string(),
        expectation: TerminalQueryExpectation::Xtversion,
    }
}

/// XTVERSION result helper, matching old `isXtermJs()` async probe branch.
pub fn xtversion_is_xterm_js(name: &str) -> bool {
    name.starts_with("xterm.js")
}

fn strip_osc_response(sequence: &str) -> Option<&str> {
    let body = sequence.strip_prefix("\x1b]")?;
    body.strip_suffix('\x07')
        .or_else(|| body.strip_suffix("\x1b\\"))
}

fn strip_xtversion_response(sequence: &str) -> Option<&str> {
    let body = sequence.strip_prefix("\x1bP>|")?;
    body.strip_suffix('\x07')
        .or_else(|| body.strip_suffix("\x1b\\"))
}

fn split_pair(input: &str, separator: char) -> Option<(&str, &str)> {
    let mut parts = input.split(separator);
    let first = parts.next()?;
    let second = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some((first, second))
}

fn split_numeric_params(params: &str) -> Option<Vec<u16>> {
    if params.is_empty() {
        return Some(Vec::new());
    }
    params.split(';').map(parse_u16).collect()
}

fn parse_u16(value: &str) -> Option<u16> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_response_parser_matches_legacy_csi_responses() {
        assert_eq!(
            parse_terminal_response("\x1b[?2026;1$y"),
            Some(TerminalResponse::Decrpm {
                mode: 2026,
                status: DECRPM_SET,
            })
        );
        assert_eq!(
            parse_terminal_response("\x1b[?1;2c"),
            Some(TerminalResponse::Da1 { params: vec![1, 2] })
        );
        assert_eq!(
            parse_terminal_response("\x1b[>0;95;0c"),
            Some(TerminalResponse::Da2 {
                params: vec![0, 95, 0]
            })
        );
        assert_eq!(
            parse_terminal_response("\x1b[?5u"),
            Some(TerminalResponse::KittyKeyboard { flags: 5 })
        );
        assert_eq!(
            parse_terminal_response("\x1b[?12;34R"),
            Some(TerminalResponse::CursorPosition { row: 12, col: 34 })
        );
    }

    #[test]
    fn terminal_response_parser_matches_legacy_osc_and_xtversion_responses() {
        assert_eq!(
            parse_terminal_response("\x1b]11;rgb:0000/0000/0000\x07"),
            Some(TerminalResponse::Osc {
                code: 11,
                data: "rgb:0000/0000/0000".to_string(),
            })
        );
        assert_eq!(
            parse_terminal_response("\x1b]10;#ffffff\x1b\\"),
            Some(TerminalResponse::Osc {
                code: 10,
                data: "#ffffff".to_string(),
            })
        );
        assert_eq!(
            parse_terminal_response("\x1bP>|xterm.js(5.5.0)\x1b\\"),
            Some(TerminalResponse::Xtversion {
                name: "xterm.js(5.5.0)".to_string(),
            })
        );
        assert_eq!(
            parse_terminal_response("\x1bP>|ghostty 1.2.0\x07"),
            Some(TerminalResponse::Xtversion {
                name: "ghostty 1.2.0".to_string(),
            })
        );
    }

    #[test]
    fn terminal_response_parser_rejects_key_like_or_malformed_sequences() {
        assert_eq!(parse_terminal_response("\x1b[13;2u"), None);
        assert_eq!(parse_terminal_response("\x1b[1;2R"), None);
        assert_eq!(parse_terminal_response("\x1b[?abc;1$y"), None);
        assert_eq!(parse_terminal_response("\x1b]11rgb\x07"), None);
    }

    #[test]
    fn terminal_query_sequences_match_legacy_terminal_querier() {
        assert_eq!(decrqm_query(2026), "\x1b[?2026$p");
        assert_eq!(DA1_QUERY, "\x1b[c");
        assert_eq!(da2_query(), "\x1b[>c");
        assert_eq!(kitty_keyboard_query(), "\x1b[?u");
        assert_eq!(cursor_position_query(), "\x1b[?6n");
        assert_eq!(osc_color_query(11), "\x1b]11;?\x1b\\");
        assert_eq!(XTVERSION_QUERY, "\x1b[>0q");
    }

    #[test]
    fn xtversion_xterm_js_detection_matches_legacy_prefix_check() {
        assert!(xtversion_is_xterm_js("xterm.js(5.5.0)"));
        assert!(!xtversion_is_xterm_js("ghostty 1.2.0"));
    }

    #[test]
    fn terminal_querier_state_matches_legacy_first_matching_response() {
        let mut querier = TerminalQuerierState::new();
        let (xt_id, xt_request) = querier.send(xtversion());
        let (da2_id, da2_request) = querier.send(da2());

        assert_eq!(xt_request, XTVERSION_QUERY);
        assert_eq!(da2_request, da2_query());
        assert_eq!(querier.pending_len(), 2);

        let resolutions = querier.on_response(TerminalResponse::Da2 {
            params: vec![0, 95, 0],
        });
        assert_eq!(
            resolutions,
            vec![TerminalQueryResolution::Matched {
                id: da2_id,
                response: TerminalResponse::Da2 {
                    params: vec![0, 95, 0],
                },
            }]
        );
        assert_eq!(querier.pending_len(), 1);

        let resolutions = querier.on_response(TerminalResponse::Xtversion {
            name: "xterm.js(5.5.0)".to_string(),
        });
        assert_eq!(
            resolutions,
            vec![TerminalQueryResolution::Matched {
                id: xt_id,
                response: TerminalResponse::Xtversion {
                    name: "xterm.js(5.5.0)".to_string(),
                },
            }]
        );
        assert_eq!(querier.pending_len(), 0);
    }

    #[test]
    fn terminal_querier_state_flush_marks_prior_unmatched_queries_unsupported() {
        let mut querier = TerminalQuerierState::new();
        let (xt_id, _) = querier.send(xtversion());
        let (flush_id, flush_request) = querier.flush();

        assert_eq!(flush_request, DA1_QUERY);
        assert_eq!(querier.pending_len(), 2);

        let resolutions = querier.on_response(TerminalResponse::Da1 { params: vec![1, 2] });
        assert_eq!(
            resolutions,
            vec![
                TerminalQueryResolution::Unsupported { id: xt_id },
                TerminalQueryResolution::Flushed { id: flush_id },
            ]
        );
        assert_eq!(querier.pending_len(), 0);
    }

    #[test]
    fn terminal_querier_state_keeps_later_batches_after_first_sentinel() {
        let mut querier = TerminalQuerierState::new();
        let (first_query, _) = querier.send(xtversion());
        let (first_flush, _) = querier.flush();
        let (second_query, _) = querier.send(da2());
        let (second_flush, _) = querier.flush();

        let first = querier.on_response(TerminalResponse::Da1 { params: vec![] });
        assert_eq!(
            first,
            vec![
                TerminalQueryResolution::Unsupported { id: first_query },
                TerminalQueryResolution::Flushed { id: first_flush },
            ]
        );
        assert_eq!(querier.pending_len(), 2);

        let second = querier.on_response(TerminalResponse::Da1 { params: vec![1] });
        assert_eq!(
            second,
            vec![
                TerminalQueryResolution::Unsupported { id: second_query },
                TerminalQueryResolution::Flushed { id: second_flush },
            ]
        );
        assert_eq!(querier.pending_len(), 0);
    }
}
