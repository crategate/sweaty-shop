//! OpenAI Chat Completions with streaming. The one protocol every leg speaks.
//!
//! Request fields that differ per model come from `models.toml` as
//! `extra_body`, so a provider quirk is a data edit.

use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::{ready, StreamExt};
use serde_json::json;

use super::{ChatMessage, ProviderError, StreamItem, ToolSpec};
use crate::catalog::Model;
use crate::event::{StopReason, ToolCallRec, Usage};
use crate::secrets::Secret;

pub fn build_body(
    model: &Model,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
    effort: &str,
    max_tokens: u64,
) -> serde_json::Value {
    // Most vendors read reasoning back only on a turn that called tools. One
    // reads it on every turn, and the model file says which.
    let messages: Vec<ChatMessage> = messages
        .iter()
        .map(|message| {
            if model.reasoning_every_turn || message.tool_calls.is_some() || message.role != "assistant" {
                message.clone()
            } else {
                ChatMessage { reasoning_content: None, ..message.clone() }
            }
        })
        .collect();
    let mut body = json!({
        "model": model.id,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
        "max_tokens": max_tokens,
    });
    if !effort.is_empty() && effort != "none" {
        body["reasoning_effort"] = json!(effort);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| json!({
                "type": "function",
                "function": { "name": t.name, "description": t.description, "parameters": t.parameters }
            }))
            .collect::<Vec<_>>());
    }
    if let Some(extra) = model.extra_body.as_ref().and_then(|v| v.as_table()) {
        if let Some(obj) = body.as_object_mut() {
            for (k, v) in extra {
                if let Ok(v) = serde_json::to_value(v) {
                    obj.insert(k.clone(), v);
                }
            }
        }
    }
    body
}

type Item = Result<StreamItem, ProviderError>;
type ItemStream = Pin<Box<dyn futures::Stream<Item = Item> + Send>>;

/// Start a streaming completion. The HTTP status is checked inside the stream,
/// so a 429 arrives as [`ProviderError::RateLimited`] and the caller can fail over.
pub fn stream(
    client: reqwest::Client,
    base_url: &str,
    api_key: Option<Secret>,
    user_agent: &str,
    body: serde_json::Value,
) -> ItemStream {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let base = base_url.to_string();
    let mut req = client
        .post(url)
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .json(&body);
    if let Some(key) = &api_key {
        req = req.bearer_auth(key.expose());
    }
    let start = async move {
        let resp = req.send().await.map_err(|e| {
            if e.is_connect() {
                ProviderError::Unreachable(base)
            } else {
                ProviderError::Bad(e.to_string())
            }
        })?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let body = body.chars().take(600).collect();
            return if status.as_u16() == 429 {
                Err(ProviderError::RateLimited(body))
            } else {
                Err(ProviderError::Http { status: status.as_u16(), body })
            };
        }
        Ok(CompletionStream {
            inner: Box::pin(resp.bytes_stream()),
            parser: super::sse::SseParser::new(),
            queue: VecDeque::new(),
            done: false,
        })
    };
    Box::pin(futures::stream::once(start).flat_map(|result| match result {
        Err(e) => Box::pin(futures::stream::once(async move { Err(e) })) as ItemStream,
        Ok(s) => Box::pin(s) as ItemStream,
    }))
}

/// Bytes in, parsed items out. A network read can carry many events, so every
/// one of them is queued and handed over in order. Nothing is dropped.
struct CompletionStream {
    inner: Pin<Box<dyn futures::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>,
    parser: super::sse::SseParser,
    queue: VecDeque<Item>,
    done: bool,
}

impl CompletionStream {
    fn absorb(&mut self, events: Vec<super::sse::SseEvent>) {
        for event in events {
            match parse_data(&event.data) {
                Ok(None) => {}
                Ok(Some(item)) => {
                    let is_done = item == StreamItem::Done;
                    self.queue.push_back(Ok(item));
                    if is_done {
                        self.done = true;
                    }
                }
                Err(e) => {
                    self.queue.push_back(Err(e));
                    self.done = true;
                }
            }
        }
    }
}

impl futures::Stream for CompletionStream {
    type Item = Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Item>> {
        let this = &mut *self;
        loop {
            if let Some(item) = this.queue.pop_front() {
                return Poll::Ready(Some(item));
            }
            if this.done {
                return Poll::Ready(None);
            }
            match ready!(this.inner.as_mut().poll_next(cx)) {
                Some(Err(e)) => {
                    this.done = true;
                    return Poll::Ready(Some(Err(ProviderError::Bad(e.to_string()))));
                }
                Some(Ok(bytes)) => {
                    let events = this.parser.push(&bytes);
                    this.absorb(events);
                }
                None => {
                    let tail = this.parser.finish();
                    this.done = true;
                    this.absorb(tail);
                    this.queue.push_back(Ok(StreamItem::Done));
                }
            }
        }
    }
}

/// Parse one `data:` payload. `None` for keep-alives and empty frames.
pub fn parse_data(data: &str) -> Result<Option<StreamItem>, ProviderError> {
    let data = data.trim();
    if data.is_empty() || data.starts_with(':') {
        return Ok(None);
    }
    if data == "[DONE]" {
        return Ok(Some(StreamItem::Done));
    }
    let v: serde_json::Value =
        serde_json::from_str(data).map_err(|e| ProviderError::Bad(format!("{e} in {}", data.chars().take(200).collect::<String>())))?;
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(ProviderError::Bad(format!("stream error {err}")));
    }
    if let Some(usage) = v.get("usage").filter(|u| u.is_object()) {
        return Ok(Some(StreamItem::Usage(usage_from(usage))));
    }
    let mut saw_frame = false;
    if let Some(choices) = v.get("choices").and_then(|c| c.as_array()) {
        for choice in choices {
            saw_frame = true;
            let delta = choice.get("delta");
            if let Some(r) = delta
                .and_then(|d| d.get("reasoning_content").or_else(|| d.get("reasoning")))
                .and_then(|r| r.as_str())
                .filter(|s| !s.is_empty())
            {
                return Ok(Some(StreamItem::Reasoning(r.to_string())));
            }
            if let Some(c) = delta.and_then(|d| d.get("content")).and_then(|c| c.as_str()).filter(|s| !s.is_empty()) {
                return Ok(Some(StreamItem::Text(c.to_string())));
            }
            if let Some(calls) = delta.and_then(|d| d.get("tool_calls")).and_then(|c| c.as_array()) {
                for call in calls {
                    let index = call.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                    let function = call.get("function");
                    let args = function.and_then(|f| f.get("arguments")).and_then(|a| a.as_str()).unwrap_or("");
                    let name = function.and_then(|f| f.get("name")).and_then(|n| n.as_str()).map(str::to_string);
                    let id = call.get("id").and_then(|i| i.as_str()).filter(|s| !s.is_empty()).map(str::to_string);
                    if !args.is_empty() || name.is_some() || id.is_some() {
                        return Ok(Some(StreamItem::ToolArgs { call: index, id, name, args: args.to_string() }));
                    }
                }
            }
            if let Some(finish) = choice.get("finish_reason").and_then(|f| f.as_str()) {
                return Ok(Some(StreamItem::Finish(super::stop_reason(Some(finish)))));
            }
        }
    }
    if saw_frame {
        return Ok(None);
    }
    Ok(None)
}

/// Pull usage out of either the Chat Completions or the Responses field names.
pub fn usage_from(v: &serde_json::Value) -> Usage {
    let n = |path: &[&str]| -> u64 {
        let mut cur = v;
        for p in path {
            cur = &cur[*p];
        }
        cur.as_u64().unwrap_or(0)
    };
    let input = n(&["prompt_tokens"]).max(n(&["input_tokens"]));
    let output = n(&["completion_tokens"]).max(n(&["output_tokens"]));
    let cached = n(&["prompt_tokens_details", "cached_tokens"])
        .max(n(&["input_tokens_details", "cached_tokens"]))
        .min(input);
    Usage { input, cached, output, estimated: false }
}

/// A turn while it is being assembled.
#[derive(Default, Debug)]
pub struct TurnAcc {
    pub reasoning: String,
    pub text: String,
    pub calls: Vec<ToolCallRec>,
    raw_args: std::collections::HashMap<usize, String>,
    pub usage: Option<Usage>,
}

impl TurnAcc {
    pub fn absorb(&mut self, item: StreamItem) {
        match item {
            StreamItem::Reasoning(s) => self.reasoning.push_str(&s),
            StreamItem::Text(s) => self.text.push_str(&s),
            StreamItem::Usage(u) => self.usage = Some(u),
            StreamItem::ToolArgs { call, id, name, args } => {
                while self.calls.len() <= call {
                    self.calls.push(ToolCallRec::default());
                }
                let slot = &mut self.calls[call];
                if let Some(id) = id {
                    slot.id = id;
                }
                if let Some(name) = name {
                    slot.tool = name;
                }
                self.raw_args.entry(call).or_default().push_str(&args);
            }
            StreamItem::Finish(_) | StreamItem::Done => {}
        }
    }

    /// Call ids on every call and parsed arguments. Arguments that are not
    /// valid JSON stay as `Null`, so the model sees the error and can retry.
    pub fn finish(&mut self) {
        for (i, call) in self.calls.iter_mut().enumerate() {
            if call.id.is_empty() {
                call.id = format!("call_{i}");
            }
            let raw = self.raw_args.remove(&i).unwrap_or_default();
            call.arguments = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
        }
    }
}

/// Fold a stream into one finished turn, passing every live item to `on_item`
/// on the way through.
pub async fn collect(
    mut stream: ItemStream,
    mut on_item: impl FnMut(StreamItem),
) -> Result<(TurnAcc, StopReason), ProviderError> {
    let mut acc = TurnAcc::default();
    let mut stop = StopReason::Stop;
    let mut finished = false;
    while let Some(item) = stream.next().await {
        let item = item?;
        match &item {
            StreamItem::Done => {}
            StreamItem::Finish(reason) => stop = *reason,
            _ => on_item(item.clone()),
        }
        acc.absorb(item);
        finished = true;
    }
    if !finished {
        return Err(ProviderError::Bad("empty stream".into()));
    }
    acc.finish();
    Ok((acc, stop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_carries_the_model_specific_fields() {
        let catalog: crate::catalog::Catalog = toml::from_str(crate::catalog::DEFAULT_MODELS).unwrap();
        let model = catalog.model("glm-5.4").unwrap().clone();
        let body = build_body(&model, &[ChatMessage::user("hi")], &[], "high", 512);
        assert_eq!(body["model"], "glm-5.4");
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("tools").is_none());
    }

    #[test]
    fn effort_none_sends_no_effort_field() {
        let catalog: crate::catalog::Catalog = toml::from_str(crate::catalog::DEFAULT_MODELS).unwrap();
        let model = catalog.model("local-qwen35-4b").unwrap().clone();
        let body = build_body(&model, &[ChatMessage::user("hi")], &[], "none", 512);
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn parse_delta_shapes() {
        let r = parse_data(r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#).unwrap();
        assert_eq!(r, Some(StreamItem::Reasoning("think".into())));
        let t = parse_data(r#"{"choices":[{"delta":{"content":"hi"}}]}"#).unwrap();
        assert_eq!(t, Some(StreamItem::Text("hi".into())));
        let c = parse_data(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{\"p"}}]}}]}"#,
        )
        .unwrap();
        assert!(matches!(c, Some(StreamItem::ToolArgs { call: 0, id: Some(_), name: Some(_), args: _ })));
        let f = parse_data(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#).unwrap();
        assert_eq!(f, Some(StreamItem::Finish(StopReason::ToolCalls)));
        assert_eq!(parse_data("[DONE]").unwrap(), Some(StreamItem::Done));
        assert!(parse_data("data: {broken").is_err());
    }

    #[test]
    fn usage_reads_either_field_naming() {
        let u = usage_from(&json!({"prompt_tokens": 100, "completion_tokens": 20, "prompt_tokens_details": {"cached_tokens": 40}}));
        assert_eq!((u.input, u.cached, u.output), (100, 40, 20));
        let u = usage_from(&json!({"input_tokens": 10, "output_tokens": 5, "input_tokens_details": {"cached_tokens": 99}}));
        assert_eq!((u.input, u.cached, u.output), (10, 10, 5), "cached never exceeds input");
    }

    #[test]
    fn fragments_assemble_into_calls() {
        let mut acc = TurnAcc::default();
        acc.absorb(StreamItem::Text("Let me".into()));
        acc.absorb(StreamItem::ToolArgs { call: 0, id: Some("a".into()), name: Some("read".into()), args: "{\"path\":".into() });
        acc.absorb(StreamItem::ToolArgs { call: 0, id: None, name: None, args: "\"x\"}".into() });
        acc.absorb(StreamItem::ToolArgs { call: 1, id: Some("b".into()), name: Some("bash".into()), args: "{broken".into() });
        acc.finish();
        assert_eq!(acc.text, "Let me");
        assert_eq!(acc.calls.len(), 2);
        assert_eq!(acc.calls[0].tool, "read");
        assert_eq!(acc.calls[0].arguments["path"], "x");
        assert_eq!(acc.calls[1].id, "b");
        assert!(acc.calls[1].arguments.is_null(), "broken arguments stay null instead of inventing a value");
    }

    /// One network read carrying three events must hand over three items.
    #[test]
    fn a_batch_of_events_is_never_dropped() {
        use super::super::sse::SseParser;
        let chunk = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let events = SseParser::new().push(chunk.as_bytes());
        let items: Vec<_> = events.iter().filter_map(|e| parse_data(&e.data).unwrap()).collect();
        assert_eq!(items.len(), 4);
    }
}
