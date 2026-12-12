//! A small server-sent-events parser. Stateful, allocation light, tolerant of
//! `\n`, `\r\n`, and `\r` line endings.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    #[allow(dead_code)]
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    data: Vec<String>,
    event: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes. Returns every event that completed.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            let Some(pos) = self.buffer.iter().position(|&b| b == b'\n' || b == b'\r') else {
                break;
            };
            // swallow the \n of a \r\n pair
            let end = if self.buffer[pos] == b'\r' && self.buffer.get(pos + 1) == Some(&b'\n') {
                pos + 2
            } else {
                pos + 1
            };
            let line: Vec<u8> = self.buffer.drain(..end).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - (end - pos)]);
            if line.is_empty() {
                if !self.data.is_empty() {
                    out.push(SseEvent { event: self.event.take(), data: self.data.join("\n") });
                    self.data.clear();
                }
                self.event = None;
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            } else if let Some(rest) = line.strip_prefix("event:") {
                self.event = Some(rest.trim().to_string());
            }
            // comments and field names this parser ignores are dropped
        }
        if self.buffer.len() > 1_048_576 {
            self.buffer.clear();
        }
        out
    }

    /// Flush whatever is left after the stream ends.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if !self.buffer.is_empty() {
            let line = String::from_utf8_lossy(&self.buffer).to_string();
            self.buffer.clear();
            if let Some(rest) = line.strip_prefix("data:") {
                self.data.push(rest.trim().to_string());
            }
        }
        if !self.data.is_empty() {
            out.push(SseEvent { event: self.event.take(), data: self.data.join("\n") });
            self.data.clear();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_events_on_any_line_ending() {
        let mut p = SseParser::new();
        let out = p.push(b"data: one\r\n\r\ndata: two\n\n");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].data, "one");
        assert_eq!(out[1].data, "two");
    }

    #[test]
    fn a_chunk_split_mid_line_is_reassembled() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: {\"par").is_empty());
        let out = p.push(b"tial\":true}\n\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, "{\"partial\":true}");
    }

    #[test]
    fn finish_flushes_an_undelimited_tail() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: [DONE]").is_empty());
        assert_eq!(p.finish()[0].data, "[DONE]");
    }

    #[test]
    fn comments_are_ignored() {
        let mut p = SseParser::new();
        let out = p.push(b": keep alive\n\ndata: x\n\n");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, "x");
    }
}
