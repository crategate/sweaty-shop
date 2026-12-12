//! The loop. Stream, persist, run tools, repeat, honor the cancel token.
//! One tokio task per agent. [shelf: harness/architecture/headless-core-thin-client]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures::StreamExt;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::budget;
use crate::config::ShopConfig;
use crate::ctx::AppCtx;
use crate::event::{AgentId, Bus, Charge, Event, StopReason, Usage};
use crate::policy;
use crate::provider::{openai, ChatMessage, StreamItem};
use crate::secrets::Secrets;
use crate::shift::{new_id, ShiftStore};
use crate::tools::{cap_end, specs, Tool, ToolCtx, ToolOutput, HISTORY_BYTES};

/// The ceilings of one run. Every loop in the Shop has a ceiling.
#[derive(Clone, Debug)]
pub struct Caps {
    pub max_turns: u32,
    pub max_output_tokens: u64,
    pub stall_secs: u64,
}

impl Caps {
    pub fn from_config(cfg: &ShopConfig) -> Self {
        Caps { max_turns: cfg.agent.max_turns, max_output_tokens: cfg.agent.max_output_tokens, stall_secs: cfg.agent.stall_secs }
    }
}

pub struct AgentSpec {
    pub agent: AgentId,
    /// A model id from `models.toml`. Chosen by the router or named by the boss.
    pub model: String,
    pub effort: String,
    /// How much of the profile's character rides along, 0.0 to 1.0.
    pub persona: f64,
    pub system: String,
    /// The boss's message or the unit card. Becomes the last user turn.
    pub context: String,
    /// Earlier turns of the same thread. Empty for a fresh contractor.
    pub history: Vec<ChatMessage>,
    pub tools: Vec<Arc<dyn Tool>>,
    pub caps: Caps,
    /// Directories this agent may write. Empty means the whole project.
    pub scope: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct RunSummary {
    pub turns: u32,
    pub usage: Usage,
    pub charge: Charge,
    /// Why the run ended, in words.
    pub reason: String,
}

/// Who runs, on what, with which tools. The one builder the headless run and
/// the desk share, so neither can drift. No profile owns a model or an effort.
/// The caller names both. [shelf: .agents/staff-and-routing]
#[allow(clippy::too_many_arguments)]
pub fn spec_for(
    shop: &AppCtx,
    text: &str,
    who: Option<&str>,
    model: String,
    effort: String,
    persona: f64,
    max_turns: Option<u32>,
    history: Vec<ChatMessage>,
) -> anyhow::Result<AgentSpec> {
    let profile = match who {
        // A contractor by number, `2`, or by badge, `c-002`.
        Some(id) if id.chars().all(|c| c.is_ascii_digit()) => crate::staff::Staff::contractor(id.parse()?),
        Some(id) if id.strip_prefix("c-").is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())) => {
            crate::staff::Staff::contractor(id[2..].parse()?)
        }
        Some(id) => shop.staff.get(id).cloned().ok_or_else(|| anyhow::anyhow!("no staff profile named {id}. It may be fired."))?,
        None => crate::staff::Staff::contractor(1),
    };
    let catalog_model = shop.catalog.model(&model).ok_or_else(|| anyhow::anyhow!("{model} is not in models.toml"))?;
    if !catalog_model.efforts.contains(&effort) {
        anyhow::bail!("{model} takes effort {}, not {effort}", catalog_model.efforts.join(", "));
    }
    let tools = crate::tools::for_capabilities(&profile.capabilities);
    let index = std::fs::read_to_string(shop.root.join("AGENTS.md")).ok();
    // Every prompt runs one shelf search. The top pieces ride along, with the date each was verified.
    let shelf: Vec<(String, String)> = shop
        .shelf
        .top(text, 3)
        .into_iter()
        .map(|(path, piece)| {
            let date = shop.shelf.verified(&path).map(|d| format!("  verified {d}")).unwrap_or_default();
            (format!("{path}{date}"), piece)
        })
        .collect();
    let prompt = crate::prompt::assemble(&profile, persona, text, index.as_deref(), &shelf);
    Ok(AgentSpec {
        agent: AgentId::from(profile.id.as_str()),
        model,
        effort,
        persona,
        system: prompt.system,
        context: prompt.context,
        history,
        tools,
        caps: Caps { max_turns: max_turns.unwrap_or(shop.cfg.agent.max_turns), ..Caps::from_config(&shop.cfg) },
        scope: vec![],
    })
}

/// The meter of a spec's prompt, one line. Every section is counted.
pub fn meter(spec: &AgentSpec) -> String {
    format!("{} prompt tokens", crate::prompt::tokens(&spec.system) + crate::prompt::tokens(&spec.context))
}

/// Run one agent until it finishes, hits a ceiling, or is stopped.
pub async fn run(
    shop: Arc<AppCtx>,
    store: Arc<ShiftStore>,
    bus: Bus,
    approvals: Option<policy::Approvals>,
    spec: AgentSpec,
    token: CancellationToken,
) -> RunSummary {
    let agent = spec.agent.clone();
    bus.publish(Event::User { id: new_id("user"), agent: agent.clone(), text: spec.context.clone() });
    bus.publish(Event::AgentStarted { agent: agent.clone(), model: spec.model.clone(), effort: spec.effort.clone(), persona: spec.persona });
    let summary = drive(shop, store, bus.clone(), approvals, spec, token).await;
    bus.publish(Event::AgentStopped { agent, reason: summary.reason.clone() });
    summary
}

fn stop(reason: impl Into<String>, turns: u32) -> RunSummary {
    RunSummary { turns, reason: reason.into(), ..Default::default() }
}

async fn drive(
    shop: Arc<AppCtx>,
    store: Arc<ShiftStore>,
    bus: Bus,
    approvals: Option<policy::Approvals>,
    spec: AgentSpec,
    token: CancellationToken,
) -> RunSummary {
    let agent = spec.agent.clone();
    let Some(model) = shop.catalog.model(&spec.model).cloned() else {
        return stop(format!("{} is not in models.toml", spec.model), 0);
    };
    let Some(provider) = shop.catalog.provider_of(&model).cloned() else {
        return stop(format!("provider {} is not in models.toml", model.provider), 0);
    };
    let key = shop.key_for(&provider);
    if !provider.api_key_env.is_empty() && key.is_none() {
        return stop(format!("no key. Set {} in ~/.config/llm/api-keys.env", provider.api_key_env), 0);
    }
    // A money provider with nothing left to spend is refused before the first call.
    if let Ok(Some(balance)) = shop.catalog.balance(&shop.http, &provider, key.as_ref()).await {
        if balance <= 0.0 {
            return stop(format!("{} has a balance of ${balance:.2}. Top up the account first.", provider.label), 0);
        }
    }

    let tool_ctx = ToolCtx {
        shop: shop.clone(),
        store: store.clone(),
        bus: bus.clone(),
        agent: agent.clone(),
        scope: spec.scope.clone(),
        rules: shop.policy.clone(),
        approvals,
        strict: Default::default(),
    };
    let heartbeat = ticker(bus.clone(), agent.clone(), token.clone());
    let mut history = vec![ChatMessage::system(&spec.system)];
    history.extend(spec.history.iter().cloned());
    history.push(ChatMessage::user(&spec.context));
    let specs = specs(&spec.tools);
    let stall = Duration::from_secs(spec.caps.stall_secs.max(1));
    let mut summary = RunSummary::default();
    let mut reason = String::from("done");
    let mut finished = false;

    for turn in 0..spec.caps.max_turns {
        summary.turns = turn + 1;
        if token.is_cancelled() {
            reason = "stopped by the boss".into();
            break;
        }
        let body = openai::build_body(&model, &history, &specs, &spec.effort, spec.caps.max_output_tokens);
        let mut stream = openai::stream(shop.llm.clone(), &provider.base_url, key.clone(), &shop.cfg.web.user_agent, body);
        let mut acc = openai::TurnAcc::default();
        let mut items = 0usize;
        let mut failure = None;
        loop {
            tokio::select! {
                _ = token.cancelled() => { failure = Some("stopped by the boss".to_string()); break }
                next = tokio::time::timeout(stall, stream.next()) => match next {
                    Err(_) => { failure = Some(format!("stalled. No tokens for {} seconds", stall.as_secs())); break }
                    Ok(None) => break,
                    Ok(Some(Err(e))) => { failure = Some(e.to_string()); break }
                    Ok(Some(Ok(item))) => { items += 1; publish_delta(&bus, &agent, &item); acc.absorb(item); }
                }
            }
        }
        if let Some(why) = failure {
            reason = why;
            break;
        }
        if items == 0 {
            reason = "the model returned an empty stream".into();
            break;
        }
        acc.finish();
        let usage = acc.usage.unwrap_or_else(|| estimate(&history, &acc));
        let charge = shop.catalog.charge(&model.id, &usage, Utc::now());
        summary.usage += usage;
        summary.charge += charge;
        bus.publish(Event::Usage {
            agent: agent.clone(),
            provider: provider.id.clone(),
            model: model.id.clone(),
            effort: spec.effort.clone(),
            usage,
            charge,
        });
        shop.ledger.append(&budget::Record {
            ts: crate::shift::now(),
            shift: store.id.clone(),
            agent: agent.0.clone(),
            provider: provider.id.clone(),
            model: model.id.clone(),
            effort: spec.effort.clone(),
            usage,
            charge,
        });
        tracing::info!(agent = %agent, model = %model.id, input = usage.input, output = usage.output, %charge, "turn {} of {}", turn + 1, spec.caps.max_turns);

        let stop = if acc.calls.is_empty() { StopReason::Stop } else { StopReason::ToolCalls };
        let event = Event::Assistant {
            id: new_id("asst"),
            agent: agent.clone(),
            model: model.id.clone(),
            reasoning: acc.reasoning.clone(),
            text: acc.text.clone(),
            tool_calls: acc.calls.clone(),
            usage,
            stop,
        };
        bus.publish(event.clone());
        if acc.calls.is_empty() {
            finished = true;
            break;
        }
        history.push(ChatMessage::assistant(&event).expect("an Assistant event builds an assistant message"));

        for call in &acc.calls {
            let interrupted = token.is_cancelled();
            let output = if interrupted {
                None
            } else {
                tokio::select! {
                    _ = token.cancelled() => None,
                    output = run_tool(&tool_ctx, &spec.tools, call) => Some(output),
                }
            };
            let (tool, output) = match output {
                Some(pair) => pair,
                None => (call.tool.clone(), ToolOutput::error("Interrupted by the boss. Not run.")),
            };
            bus.publish(Event::ToolResult {
                agent: agent.clone(),
                call_id: call.id.clone(),
                tool: tool.clone(),
                ok: output.ok,
                summary: output.summary.clone(),
            });
            if let Some(change) = &output.change {
                bus.publish(Event::FileChange {
                    agent: agent.clone(),
                    call_id: call.id.clone(),
                    path: change.path.display().to_string(),
                    patch: change.patch.clone(),
                    added: change.added,
                    removed: change.removed,
                    checkpoint: change.checkpoint.clone(),
                    after: change.after.clone(),
                });
            }
            let _ = store.save_tool_output(&call.id, &output.content);
            let seen = if output.ok { cap_end(&output.content, HISTORY_BYTES, "tool output") } else { format!("ERROR. {}", cap_end(&output.content, HISTORY_BYTES, "tool output")) };
            history.push(ChatMessage::tool(&call.id, seen));
        }
        if token.is_cancelled() {
            reason = "stopped by the boss".into();
            break;
        }
    }
    heartbeat.abort();
    if !finished && reason == "done" {
        reason = format!("hit the turn cap of {} without finishing", spec.caps.max_turns);
    }
    summary.reason = reason;
    summary
}

async fn run_tool(ctx: &ToolCtx, tools: &[Arc<dyn Tool>], call: &crate::event::ToolCallRec) -> (String, ToolOutput) {
    match tools.iter().find(|t| t.spec().name == call.tool) {
        Some(tool) => (call.tool.clone(), tool.call(ctx, call.arguments.clone()).await),
        None => {
            let names: Vec<String> = tools.iter().map(|t| t.spec().name).collect();
            (call.tool.clone(), ToolOutput::error(format!("no tool named {}. Available: {}", call.tool, names.join(", "))))
        }
    }
}

fn publish_delta(bus: &Bus, agent: &AgentId, item: &StreamItem) {
    match item {
        StreamItem::Reasoning(text) => bus.publish(Event::ReasoningDelta { agent: agent.clone(), text: text.clone() }),
        StreamItem::Text(text) => bus.publish(Event::TextDelta { agent: agent.clone(), text: text.clone() }),
        StreamItem::ToolArgs { call, name, args, .. } => bus.publish(Event::ToolArgsDelta {
            agent: agent.clone(),
            call: *call,
            text: format!("{}{args}", name.as_deref().map(|n| format!("{n} ")).unwrap_or_default()),
        }),
        StreamItem::Usage(_) | StreamItem::Finish(_) | StreamItem::Done => {}
    }
}

/// Alive but quiet is different from hung. A heartbeat every five seconds says alive.
fn ticker(bus: Bus, agent: AgentId, token: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.tick().await;
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tick.tick() => bus.publish(Event::Heartbeat { agent: agent.clone() }),
            }
        }
    })
}

/// Rebuild one agent's thread from the shift log, so the next message lands on
/// top of everything already said. A thread that ended in unanswered calls gets
/// "interrupted" for each, because a tool call must always be answered.
pub fn history_from_log(store: &ShiftStore, agent: &AgentId) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::new();
    for event in store.load() {
        let mine = event.agent().is_some_and(|a| a == agent);
        match &event {
            Event::User { text, .. } if mine => out.push(ChatMessage::user(text)),
            Event::Assistant { tool_calls, .. } if mine => {
                if let Some(message) = ChatMessage::assistant(&event) {
                    out.push(message);
                }
                for call in tool_calls {
                    let full = std::fs::read_to_string(store.dir.join("tools").join(format!("{}.txt", safe_name(&call.id)))).unwrap_or_default();
                    let seen = if full.is_empty() { "no output was recorded".to_string() } else { cap_end(&full, HISTORY_BYTES, "tool output") };
                    out.push(ChatMessage::tool(&call.id, seen));
                }
            }
            // Tool results are written above, with their call, so nothing is duplicated.
            Event::ToolResult { .. } => {}
            _ => {}
        }
    }
    out
}

/// A call id made safe for a file name.
fn safe_name(call_id: &str) -> String {
    let name: String = call_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    name[..name.len().min(80)].to_string()
}

/// When a provider returns no usage, estimate and say so.
pub fn estimate(messages: &[ChatMessage], acc: &openai::TurnAcc) -> Usage {
    let input: usize = messages.iter().map(|m| m.content.chars().count() / 4).sum();
    let output = (acc.reasoning.chars().count() + acc.text.chars().count()) / 4;
    Usage { input: input as u64, cached: 0, output: output as u64, estimated: true }
}

/// Persist every event to the shift log, in bus order, with keys redacted.
///
/// One writer for the whole shift. Agents and tools only publish.
pub async fn record(store: Arc<ShiftStore>, secrets: Secrets, rx: broadcast::Receiver<Arc<Event>>) {
    record_until(store, secrets, rx, CancellationToken::new()).await
}

/// The same recorder, until `stop` is cancelled. A shift the boss left behind
/// stops taking events the moment he leaves it.
pub async fn record_until(
    store: Arc<ShiftStore>,
    secrets: Secrets,
    mut rx: broadcast::Receiver<Arc<Event>>,
    stop: CancellationToken,
) {
    loop {
        let got = tokio::select! {
            _ = stop.cancelled() => break,
            got = rx.recv() => got,
        };
        match got {
            Ok(event) => {
                if event.is_live_only() {
                    continue;
                }
                let Ok(mut value) = serde_json::to_value(event.as_ref()) else { continue };
                redact_value(&mut value, &secrets);
                if let Err(e) = store.append_json(value) {
                    tracing::error!("could not persist an event, {e}");
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => tracing::warn!("the recorder fell behind by {skipped} events"),
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

/// Keys never reach a shift file. Known values go first, then key shapes.
fn redact_value(value: &mut serde_json::Value, secrets: &Secrets) {
    match value {
        serde_json::Value::String(text) => *text = crate::scrub::scrub_keys(&secrets.redact(text)),
        serde_json::Value::Array(items) => items.iter_mut().for_each(|v| redact_value(v, secrets)),
        serde_json::Value::Object(map) => map.values_mut().for_each(|v| redact_value(v, secrets)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shift_line_never_carries_a_key() {
        let secrets = Secrets::for_test(&[("K", "sk-abcdefghijkl")]);
        let mut value = serde_json::json!({
            "t": "assistant", "reasoning": "the key is sk-abcdefghijkl", "calls": [{"arguments": {"cmd": "token ghp_abcdefghijklmnopqrstuvwxyz012345"}}],
            "checkpoint": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        });
        redact_value(&mut value, &secrets);
        let text = value.to_string();
        assert!(!text.contains("sk-abcdefghijkl") && !text.contains("ghp_"));
        assert!(text.contains("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"), "a checkpoint id is a hash, not a key");
    }
}
