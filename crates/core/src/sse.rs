//! Incremental SSE parsing for the client side of `/api/chat`.
//!
//! Pure Rust: bytes in (already decoded to text), SSE `data:` payloads out.
//! Handles `\n\n`, `\r\n\r\n`, and `\r\r` event boundaries across chunk
//! splits, multi-line `data:` fields, comment lines, and `event:`/`id:` lines.

#[derive(Debug, Default)]
pub struct SseParser {
    buf: String,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a decoded chunk; appends any complete events' data payloads.
    pub fn feed(&mut self, chunk: &str, events: &mut Vec<String>) {
        self.buf.push_str(chunk);
        // Walk the buffer once and drop what was used at the end, so a chunk
        // carrying many frames is not shifted down once per frame.
        let mut from = 0;
        while let Some((end, next)) = next_boundary(&self.buf[from..]) {
            if let Some(data) = parse_block(&self.buf[from..from + end]) {
                events.push(data);
            }
            from += next;
        }
        self.buf.drain(..from);
    }

    /// Flush a trailing block that never saw a blank-line terminator (a
    /// truncated-but-ended stream).
    pub fn finish(&mut self, events: &mut Vec<String>) {
        let rest = self.buf.clone();
        self.buf.clear();
        if rest.trim().is_empty() {
            return;
        }
        if let Some(data) = parse_block(&rest) {
            events.push(data);
        }
    }
}

/// The earliest event boundary: where the block ends and where the next one
/// starts.
fn next_boundary(buf: &str) -> Option<(usize, usize)> {
    let b = buf.as_bytes();
    for i in 0..b.len() {
        match b[i] {
            b'\n' if b.get(i + 1) == Some(&b'\n') => return Some((i, i + 2)),
            b'\r' if b[i..].starts_with(b"\r\n\r\n") => return Some((i, i + 4)),
            b'\r' if b.get(i + 1) == Some(&b'\r') => return Some((i, i + 2)),
            _ => {}
        }
    }
    None
}

/// Extract the joined `data:` payload of one event block, or None for blocks
/// without data (comments, keep-alives).
fn parse_block(block: &str) -> Option<String> {
    let mut data: Vec<&str> = Vec::new();
    for line in block.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
        // `event:`, `id:`, `retry:`, and `:` comments are ignored.
    }
    if data.is_empty() {
        None
    } else {
        Some(data.join("\n"))
    }
}

// --- OpenRouter chunk payloads ----------------------------------------------

/// `choices[0].delta.content` (streaming) or `choices[0].message.content`
/// (non-stream reply) of an SSE data payload.
pub fn delta_content(data: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    let choice = value.get("choices")?.get(0)?;
    if let Some(delta) = choice.get("delta").and_then(|d| d.get("content")) {
        if let Some(text) = delta.as_str() {
            return Some(text.to_string());
        }
    }
    choice
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .map(str::to_string)
}

/// `error.message` if the payload is an in-stream error object.
pub fn error_message(data: &str) -> Option<String> {
    error_of(&serde_json::from_str(data).ok()?)
}

pub fn error_of(value: &serde_json::Value) -> Option<String> {
    value
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .map(str::to_string)
}

/// Everything one streamed chunk can carry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChunkDelta {
    pub content: Option<String>,
    /// Reasoning / thinking text some models stream before the answer.
    pub reasoning: Option<String>,
    pub tool_calls: Vec<crate::tools::ToolCallFragment>,
    pub finish_reason: Option<String>,
    /// Pages cited by a web search the provider ran.
    pub links: Vec<crate::events::Link>,
    /// Token counts and cost; upstream sends them once, near the end.
    pub usage: Option<crate::events::Usage>,
}

fn usage_of(value: &serde_json::Value) -> Option<crate::events::Usage> {
    let u = value.get("usage").filter(|u| u.is_object())?;
    let n = |k: &str| u.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    Some(crate::events::Usage {
        prompt: n("prompt_tokens"),
        completion: n("completion_tokens"),
        cached: u.get("prompt_tokens_details").and_then(|d| d.get("cached_tokens")).and_then(|v| v.as_u64()).unwrap_or(0),
        cost: u.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0),
        ..Default::default()
    })
}

/// Parse one OpenRouter SSE `data:` payload (streaming chat chunk).
pub fn parse_chunk(data: &str) -> Option<ChunkDelta> {
    parse_chunk_value(&serde_json::from_str(data).ok()?)
}

/// Same, from a payload that is already parsed. The stream reader parses each
/// frame once and hands it here and to `error_of`.
pub fn parse_chunk_value(value: &serde_json::Value) -> Option<ChunkDelta> {
    let usage = usage_of(value);
    let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
        // The usage frame can come with an empty `choices` list.
        return usage.map(|u| ChunkDelta { usage: Some(u), ..Default::default() });
    };
    let text = |from: &str| choice.get(from).and_then(|d| d.get("content")).and_then(|c| c.as_str()).map(str::to_string);
    let mut out = ChunkDelta {
        content: text("delta").or_else(|| text("message")),
        usage,
        finish_reason: choice.get("finish_reason").and_then(|f| f.as_str()).map(str::to_string),
        ..Default::default()
    };
    let cited = ["delta", "message"].iter().filter_map(|k| choice.get(k)?.get("annotations")?.as_array()).flatten();
    out.links = cited
        .filter_map(|a| {
            let c = a.get("url_citation")?;
            let text = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            Some(crate::events::Link { url: text("url"), title: text("title") }).filter(|l| !l.url.is_empty())
        })
        .collect();
    if let Some(delta) = choice.get("delta") {
        out.reasoning = delta
            .get("reasoning")
            .or_else(|| delta.get("reasoning_content"))
            .and_then(|r| r.as_str())
            .filter(|r| !r.is_empty())
            .map(str::to_string);
        if let Some(calls) = delta.get("tool_calls").and_then(|c| c.as_array()) {
            for (pos, call) in calls.iter().enumerate() {
                let function = call.get("function");
                out.tool_calls.push(crate::tools::ToolCallFragment {
                    index: call.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(pos),
                    id: call.get("id").and_then(|v| v.as_str()).map(str::to_string),
                    name: function.and_then(|f| f.get("name")).and_then(|v| v.as_str()).map(str::to_string),
                    arguments: function.and_then(|f| f.get("arguments")).and_then(|v| v.as_str()).map(str::to_string),
                });
            }
        }
    }
    Some(out)
}

/// Model ids from a `/api/models` JSON body.
pub fn model_ids(models_json: &str) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(models_json).ok()?;
    let data = value.get("data")?.as_array()?;
    let mut ids: Vec<String> = data
        .iter()
        .filter_map(|entry| entry.get("id").and_then(|id| id.as_str()))
        .map(str::to_string)
        .collect();
    ids.dedup();
    Some(ids)
}

/// One entry of the model list, for the picker.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    /// Context window in tokens (0 = not given).
    pub context: u64,
    /// US dollars per million tokens, in and out.
    pub price: Option<(f64, f64)>,
    pub tools: bool,
    pub vision: bool,
}

pub fn model_list(models_json: &str) -> Option<Vec<ModelInfo>> {
    let value: serde_json::Value = serde_json::from_str(models_json).ok()?;
    let has = |v: Option<&serde_json::Value>, what: &str| v.and_then(|v| v.as_array()).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(what)));
    let mut out: Vec<ModelInfo> = Vec::new();
    for m in value.get("data")?.as_array()? {
        let Some(id) = m.get("id").and_then(|v| v.as_str()) else { continue };
        let price = |k: &str| m.get("pricing").and_then(|p| p.get(k)).and_then(|v| v.as_str()).and_then(|v| v.parse::<f64>().ok()).filter(|v| *v >= 0.0).map(|v| v * 1e6);
        out.push(ModelInfo {
            id: id.to_string(),
            name: m.get("name").and_then(|v| v.as_str()).unwrap_or(id).to_string(),
            context: m.get("context_length").and_then(|v| v.as_u64()).unwrap_or(0),
            price: price("prompt").zip(price("completion")),
            tools: has(m.get("supported_parameters"), "tools"),
            vision: has(m.get("architecture").and_then(|a| a.get("input_modalities")), "image"),
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_and_model_list() {
        let u = parse_chunk(r#"{"choices":[],"usage":{"prompt_tokens":120,"completion_tokens":30,"cost":0.0021,"prompt_tokens_details":{"cached_tokens":100}}}"#).unwrap().usage.unwrap();
        assert_eq!((u.prompt, u.completion, u.cached, u.cost), (120, 30, 100, 0.0021));
        let l = model_list(r#"{"data":[{"id":"a/b","name":"B","context_length":200000,"pricing":{"prompt":"0.000003","completion":"0.000015"},"supported_parameters":["tools"],"architecture":{"input_modalities":["text","image"]}},{"id":"c/d"}]}"#).unwrap();
        assert!(l[0].tools && l[0].vision && l[0].context == 200_000);
        assert!((l[0].price.unwrap().1 - 15.0).abs() < 1e-9);
        assert_eq!((l[1].name.as_str(), l[1].price), ("c/d", None));
    }

    #[test]
    fn cited_pages() {
        let c = parse_chunk(r#"{"choices":[{"delta":{"content":"","annotations":[{"type":"url_citation","url_citation":{"url":"https://a.example/x","title":"A","content":"…"}},{"type":"file"}]}}]}"#).unwrap();
        assert_eq!(c.links, [crate::events::Link { url: "https://a.example/x".into(), title: "A".into() }]);
    }

    #[test]
    fn many_frames_split_anywhere() {
        let frames: String = (0..50).map(|i| format!("data: {{\"n\":{i}}}{}", ["\n\n", "\r\n\r\n", "\r\r"][i % 3])).collect();
        for size in [1, 2, 3, 7, 1000] {
            let mut p = SseParser::new();
            let mut out = Vec::new();
            for c in frames.as_bytes().chunks(size) {
                p.feed(std::str::from_utf8(c).unwrap(), &mut out);
            }
            p.finish(&mut out);
            assert_eq!(out.len(), 50, "chunks of {size}");
            assert_eq!(out[49], "{\"n\":49}");
        }
    }

    fn collect(chunks: &[&str]) -> Vec<String> {
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        for chunk in chunks {
            parser.feed(chunk, &mut events);
        }
        parser.finish(&mut events);
        events
    }

    #[test]
    fn simple_events() {
        let events = collect(&[
            "data: {\"a\":1}\n\ndata: {\"b\":2}\n\n",
        ]);
        assert_eq!(events, vec!["{\"a\":1}", "{\"b\":2}"]);
    }

    #[test]
    fn chunks_split_anywhere() {
        // Every possible split point of a two-event stream still yields both.
        let raw = "data: one\n\ndata: two\n\n";
        for split in 0..raw.len() {
            let (a, b) = raw.split_at(split);
            let events = collect(&[a, b]);
            assert_eq!(events, vec!["one", "two"], "split at {split}");
        }
    }

    #[test]
    fn crlf_boundaries() {
        // `next` alone has no `data:` field, so that block yields nothing.
        let events = collect(&["data: a\r\ndata: b\r\n\r\nnext\r\rdata: c\n\n"]);
        assert_eq!(events, vec!["a\nb", "c"]);
    }

    #[test]
    fn comments_and_fields_ignored() {
        let events = collect(&[": keep-alive\n\nevent: x\ndata: payload\nid: 7\n\n"]);
        assert_eq!(events, vec!["payload"]);
    }

    #[test]
    fn truncated_stream_flushes() {
        let mut parser = SseParser::new();
        let mut events = Vec::new();
        parser.feed("data: partial", &mut events);
        assert!(events.is_empty());
        parser.finish(&mut events);
        assert_eq!(events, vec!["partial"]);
    }

    #[test]
    fn done_sentinel_survives() {
        let events = collect(&["data: [DONE]\n\n"]);
        assert_eq!(events, vec!["[DONE]"]);
    }

    #[test]
    fn delta_extraction() {
        assert_eq!(
            delta_content(r#"{"choices":[{"delta":{"content":"hi"}}]}"#),
            Some("hi".to_string())
        );
        assert_eq!(
            delta_content(r#"{"choices":[{"delta":{}}]}"#),
            None
        );
        assert_eq!(delta_content("[DONE]"), None);
        assert_eq!(
            delta_content(r#"{"choices":[{"message":{"content":"full"}}]}"#),
            Some("full".to_string())
        );
    }

    #[test]
    fn error_extraction() {
        assert_eq!(
            error_message(r#"{"error":{"message":"rate limited"}}"#),
            Some("rate limited".to_string())
        );
        assert_eq!(error_message(r#"{"choices":[]}"#), None);
    }

    #[test]
    fn model_ids_extraction() {
        let ids = model_ids(r#"{"data":[{"id":"x-ai/grok-4.7"},{"id":"openai/gpt-4o-mini"}]}"#);
        assert_eq!(
            ids,
            Some(vec!["x-ai/grok-4.7".to_string(), "openai/gpt-4o-mini".to_string()])
        );
        assert_eq!(model_ids(r#"{"nope":1}"#), None);
    }

    #[test]
    fn parse_chunk_reads_tool_call_fragments() {
        let d = parse_chunk(r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"write_file","arguments":"{\"pa"}}]},"finish_reason":null}]}"#).unwrap();
        assert_eq!(d.tool_calls.len(), 1);
        assert_eq!(d.tool_calls[0].name.as_deref(), Some("write_file"));
        assert_eq!(d.tool_calls[0].arguments.as_deref(), Some("{\"pa"));
        let end = parse_chunk(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#).unwrap();
        assert_eq!(end.finish_reason.as_deref(), Some("tool_calls"));
        let r = parse_chunk(r#"{"choices":[{"delta":{"reasoning":"hmm","content":""}}]}"#).unwrap();
        assert_eq!(r.reasoning.as_deref(), Some("hmm"));
        assert_eq!(parse_chunk("[DONE]"), None);
    }
}
