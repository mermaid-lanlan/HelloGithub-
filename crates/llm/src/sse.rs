//! 字节级 SSE 解码器。
//!
//! 与「按 chunk 直接 `String::from_utf8_lossy`」的做法不同，这里**先按字节
//! 缓冲，凑齐一个完整事件后再解码 UTF-8**，因此中文被 TCP 分片切断也不会乱码。
//!
//! 支持：
//! - `\n\n`、`\r\n\r\n`、`\r\n\n`、`\n\r\n` 四种分隔
//! - 多行 `data:` 拼接（按 SSE 规范用 `\n` 连接）
//! - 忽略 `:` 开头的注释行（keep-alive）
//! - 忽略未知字段

/// 一个完整的 SSE 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    /// 多行 data 已按 `\n` 拼接。
    pub data: String,
}

impl SseEvent {
    /// 是否为结束哨兵。
    pub fn is_done(&self) -> bool {
        self.data.trim() == "[DONE]"
    }
}

/// 增量解码器。可跨多次 [`SseDecoder::push`] 调用保持状态。
#[derive(Debug, Default)]
pub struct SseDecoder {
    buf: Vec<u8>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// 输入一段字节，返回其中已完整的全部事件。
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();

        while let Some((event_end, next_start)) = find_separator(&self.buf) {
            let block: Vec<u8> = self.buf[..event_end].to_vec();
            self.buf.drain(..next_start);
            // 只有在分隔符处才解码，此时 block 一定是完整 UTF-8。
            if let Ok(text) = std::str::from_utf8(&block) {
                if let Some(ev) = parse_block(text) {
                    out.push(ev);
                }
            }
        }
        out
    }

    /// 流结束时冲刷残留（正常 SSE 以空行结尾，此处只做兜底）。
    pub fn finish(&mut self) -> Option<SseEvent> {
        if self.buf.is_empty() {
            return None;
        }
        let block: Vec<u8> = std::mem::take(&mut self.buf);
        let text = String::from_utf8_lossy(&block);
        parse_block(&text)
    }

    /// 当前是否还有未完成的半截事件。
    pub fn has_pending(&self) -> bool {
        !self.buf.is_empty()
    }
}

/// 在缓冲中寻找事件分隔符，返回 `(事件内容结束位置, 下一事件起始位置)`。
fn find_separator(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        let rest = &buf[i..];
        if rest.starts_with(b"\r\n\r\n") {
            return Some((i, i + 4));
        }
        if rest.starts_with(b"\n\n") {
            return Some((i, i + 2));
        }
        if rest.starts_with(b"\r\n\n") {
            return Some((i, i + 3));
        }
        if rest.starts_with(b"\n\r\n") {
            return Some((i, i + 3));
        }
        i += 1;
    }
    None
}

/// 解析一个事件的文本内容（不含分隔符）。
fn parse_block(text: &str) -> Option<SseEvent> {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<&str> = Vec::new();

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        // 注释行 / keep-alive
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => data_lines.push(value),
            "event" => event = Some(value.to_string()),
            _ => {}
        }
    }

    if data_lines.is_empty() {
        return None;
    }

    Some(SseEvent {
        event,
        data: data_lines.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut d = SseDecoder::new();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(d.push(c));
        }
        out
    }

    #[test]
    fn parses_single_event() {
        let evs = feed_all(&[b"data: {\"a\":1}\n\n"]);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].data, "{\"a\":1}");
        assert!(evs[0].event.is_none());
    }

    #[test]
    fn parses_two_events_in_one_chunk() {
        let evs = feed_all(&[b"data: one\n\ndata: two\n\n"]);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].data, "one");
        assert_eq!(evs[1].data, "two");
    }

    #[test]
    fn handles_crlf_separator() {
        let evs = feed_all(&[b"data: hello\r\n\r\n"]);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].data, "hello");
    }

    #[test]
    fn joins_multiline_data() {
        let evs = feed_all(&[b"data: line1\ndata: line2\n\n"]);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].data, "line1\nline2");
    }

    #[test]
    fn ignores_comment_and_event_field() {
        let evs = feed_all(&[b": keep-alive\nevent: delta\ndata: x\n\n"]);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].event.as_deref(), Some("delta"));
        assert_eq!(evs[0].data, "x");
    }

    #[test]
    fn splits_multibyte_char_across_chunks() {
        // "data: 呀\n\n" —— 在「呀」的 UTF-8 三字节中间切断
        let full = "data: 呀\n\n".as_bytes().to_vec();
        let pos = full
            .windows(3)
            .position(|w| w == "呀".as_bytes())
            .expect("find 呀")
            + 1; // 切在第一个字节之后

        let mut d = SseDecoder::new();
        let first = d.push(&full[..pos]);
        assert!(first.is_empty(), "半截事件不应产出");
        assert!(d.has_pending());

        let second = d.push(&full[pos..]);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].data, "呀");
        assert!(!d.has_pending());
    }

    #[test]
    fn splits_every_byte_one_by_one() {
        let text = "data: 你好，世界\n\n";
        let bytes = text.as_bytes();
        let mut d = SseDecoder::new();
        let mut out = Vec::new();
        for b in bytes {
            out.extend(d.push(std::slice::from_ref(b)));
        }
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, "你好，世界");
    }

    #[test]
    fn detects_done_sentinel() {
        let evs = feed_all(&[b"data: [DONE]\n\n"]);
        assert_eq!(evs.len(), 1);
        assert!(evs[0].is_done());
    }

    #[test]
    fn finish_flushes_pending_without_trailing_blank_line() {
        let mut d = SseDecoder::new();
        assert!(d.push(b"data: tail").is_empty());
        let ev = d.finish().expect("flush");
        assert_eq!(ev.data, "tail");
    }

    #[test]
    fn ignores_blocks_without_data() {
        let evs = feed_all(&[b"event: ping\n\n"]);
        assert!(evs.is_empty());
    }
}
