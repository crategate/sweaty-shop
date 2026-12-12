//! Provider types. One wire protocol covers Z.ai, Kimi, and a local server,
//! OpenAI Chat Completions. [shelf: harness/providers/zai-coding-plan]

use serde::{Deserialize, Serialize};

pub mod openai;
pub mod sse;

use crate::event::{StopReason, ToolCallRec, Usage};

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    /// Sent back only on assistant turns that carry tool calls, as the thinking
    /// model vendors require for tool loops.
    pub reasoning_content: Option<String>,
    pub tool_calls: Option<Vec<ToolCallRec>>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        plain("system", text)
    }
    pub fn user(text: impl Into<String>) -> Self {
        plain("user", text)
    }
    pub fn tool(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        ChatMessage {
            role: "tool".into(),
            content: content.into(),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(call_id.into()),
            name: None,
        }
    }
    /// The wire shape the vendor wants for an assistant turn that called tools.
    pub fn assistant(turn: &crate::event::Event) -> Option<ChatMessage> {
        match turn {
            crate::event::Event::Assistant { reasoning, text, tool_calls, .. } => Some(ChatMessage {
                role: "assistant".into(),
                content: text.clone(),
                reasoning_content: if tool_calls.is_empty() { None } else { Some(reasoning.clone()) },
                tool_calls: if tool_calls.is_empty() { None } else { Some(tool_calls.clone()) },
                tool_call_id: None,
                name: None,
            }),
            _ => None,
        }
    }
}

/// The wire shape of a tool call. OpenAI's, which every provider here accepts.
#[derive(Serialize, Deserialize)]
struct WireCall {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    function: WireFunction,
}

#[derive(Serialize, Deserialize)]
struct WireFunction {
    name: String,
    /// Arguments travel as a JSON string, not as JSON.
    #[serde(serialize_with = "serialize_arguments", deserialize_with = "deserialize_arguments")]
    arguments: serde_json::Value,
}

fn serialize_arguments<S: serde::Serializer>(value: &serde_json::Value, s: S) -> Result<S::Ok, S::Error> {
    match value {
        serde_json::Value::String(text) => s.serialize_str(text),
        other => s.serialize_str(&other.to_string()),
    }
}

fn deserialize_arguments<'de, D: serde::Deserializer<'de>>(d: D) -> Result<serde_json::Value, D::Error> {
    let text = String::deserialize(d)?;
    Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
}

/// Serialized exactly as the Chat Completions schema wants it. A turn that
/// called tools carries `tool_calls` in the OpenAI shape, or the provider
/// rejects the next request with "Tool type cannot be empty".
impl Serialize for ChatMessage {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("role", &self.role)?;
        map.serialize_entry("content", &self.content)?;
        if let Some(reasoning) = &self.reasoning_content {
            map.serialize_entry("reasoning_content", reasoning)?;
        }
        if let Some(calls) = &self.tool_calls {
            let wire: Vec<WireCall> = calls
                .iter()
                .map(|c| WireCall {
                    id: c.id.clone(),
                    kind: "function".into(),
                    function: WireFunction { name: c.tool.clone(), arguments: c.arguments.clone() },
                })
                .collect();
            map.serialize_entry("tool_calls", &wire)?;
        }
        if let Some(id) = &self.tool_call_id {
            map.serialize_entry("tool_call_id", id)?;
        }
        if let Some(name) = &self.name {
            map.serialize_entry("name", name)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ChatMessage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            role: String,
            #[serde(default)]
            content: String,
            #[serde(default)]
            reasoning_content: Option<String>,
            #[serde(default)]
            tool_calls: Option<Vec<WireCall>>,
            #[serde(default)]
            tool_call_id: Option<String>,
            #[serde(default)]
            name: Option<String>,
        }
        let raw = Raw::deserialize(d)?;
        let plain = ChatMessage { role: raw.role, content: raw.content, reasoning_content: None, tool_calls: None, tool_call_id: raw.tool_call_id, name: raw.name };
        let Some(calls) = raw.tool_calls.filter(|_| plain.role == "assistant") else {
            return Ok(ChatMessage { reasoning_content: raw.reasoning_content, ..plain });
        };
        let calls = calls
            .into_iter()
            .map(|c| ToolCallRec { id: c.id, tool: c.function.name, arguments: c.function.arguments })
            .collect();
        Ok(ChatMessage { reasoning_content: raw.reasoning_content, tool_calls: Some(calls), ..plain })
    }
}

fn plain(role: &str, text: impl Into<String>) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content: text.into(),
        reasoning_content: None,
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }
}

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// A JSON schema object.
    pub parameters: serde_json::Value,
}

impl ToolSpec {
    pub fn new(name: &str, description: impl Into<String>, parameters: serde_json::Value) -> Self {
        ToolSpec { name: name.to_string(), description: description.into(), parameters }
    }
}

/// What one model call needs.
#[derive(Clone)]
pub struct ChatRequest {
    pub model: crate::catalog::Model,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub effort: String,
    pub max_tokens: u64,
}

/// Live pieces of a streaming call.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamItem {
    Reasoning(String),
    Text(String),
    /// Tool call arguments arrive in fragments, indexed by call position.
    ToolArgs { call: usize, id: Option<String>, name: Option<String>, args: String },
    Usage(Usage),
    Finish(StopReason),
    Done,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("rate limited. The window may be empty. {0}")]
    RateLimited(String),
    #[error("http {status}. {body}")]
    Http { status: u16, body: String },
    #[error("no server at {0}. Nothing is listening")]
    Unreachable(String),
    #[error("bad response. {0}")]
    Bad(String),
}

pub fn stop_reason(finish: Option<&str>) -> StopReason {
    match finish {
        Some("tool_calls") | Some("function_call") => StopReason::ToolCalls,
        Some("length") => StopReason::Length,
        Some("content_filter") => StopReason::Error,
        Some("stop") | Some("end_turn") | None => StopReason::Stop,
        Some(other) => {
            tracing::warn!("unknown finish reason {other}");
            StopReason::Stop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_that_called_tools_serializes_in_the_openai_shape() {
        let turn = crate::event::Event::Assistant {
            id: "a".into(),
            agent: crate::event::AgentId::from("c-001"),
            model: "m".into(),
            reasoning: "thinking".into(),
            text: String::new(),
            tool_calls: vec![ToolCallRec {
                id: "call_1".into(),
                tool: "read".into(),
                arguments: serde_json::json!({"path": "notes.txt"}),
            }],
            usage: Usage::default(),
            stop: StopReason::ToolCalls,
        };
        let wire = serde_json::to_value(ChatMessage::assistant(&turn).unwrap()).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "role": "assistant",
                "content": "",
                "reasoning_content": "thinking",
                "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"notes.txt\"}"}}]
            })
        );
        let result = serde_json::to_value(ChatMessage::tool("call_1", "line one")).unwrap();
        assert_eq!(result, serde_json::json!({"role": "tool", "content": "line one", "tool_call_id": "call_1"}));
        let plain = serde_json::to_value(ChatMessage::system("rules")).unwrap();
        assert_eq!(plain, serde_json::json!({"role": "system", "content": "rules"}), "nothing empty is ever sent");
    }

    #[test]
    fn a_wire_message_round_trips_back_into_the_flat_shape() {
        let raw = r#"{"role":"assistant","content":"","tool_calls":[{"id":"call_9","type":"function","function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]}"#;
        let back: ChatMessage = serde_json::from_str(raw).unwrap();
        assert_eq!(back.tool_calls.as_ref().unwrap()[0].tool, "bash");
        assert_eq!(back.tool_calls.as_ref().unwrap()[0].arguments["command"], "ls");
    }
}
