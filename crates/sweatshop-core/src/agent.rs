//! The loop. Stream, persist, run tools, repeat, honor the cancel token.
//! One tokio task per agent. [shelf: harness/architecture/headless-core-thin-client]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    /// A spend the run may not pass. A unit gets its estimate times the overrun ratio.
    pub max_charge: Option<Charge>,
}

impl Caps {
    pub fn from_config(cfg: &ShopConfig) -> Self {
        Caps { max_turns: cfg.agent.max_turns, max_output_tokens: cfg.agent.max_output_tokens, stall_secs: cfg.agent.stall_secs, max_charge: None }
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
    /// What the desk shows for it, when the text is a prompt the harness wrote.
    pub shown: Option<String>,
    /// Earlier turns of the same thread. Empty for a fresh contractor.
    pub history: Vec<ChatMessage>,
    pub tools: Vec<Arc<dyn Tool>>,
    pub caps: Caps,
    /// Directories this agent may write. Empty means the whole project.
    pub scope: Vec<PathBuf>,
    /// Where this agent works. Commands run there and relative paths resolve against it.
    /// A contractor in a swarm works in its own worktree.
    pub home: PathBuf,
    /// A reviewer reads and runs, and never writes. Its write tools are taken away.
    pub readonly: bool,
}

#[derive(Clone, Debug, Default)]
pub struct RunSummary {
    pub turns: u32,
    pub usage: Usage,
    pub charge: Charge,
    /// Why the run ended, in words.
    pub reason: String,
    /// The last text the agent said. A reply that is really JSON for the harness lands here.
    pub reply: String,
    /// Every waste flag raised during the run, each once.
    pub flags: Vec<String>,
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
        shown: None,
        history,
        tools,
        caps: Caps { max_turns: max_turns.unwrap_or(shop.cfg.agent.max_turns), ..Caps::from_config(&shop.cfg) },
        scope: vec![],
        home: shop.root.clone(),
        readonly: false,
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
    bus.publish(Event::User { id: new_id("user"), agent: agent.clone(), text: spec.context.clone(), shown: spec.shown.clone() });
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
        home: spec.home.clone(),
        rules: shop.policy.clone(),
        approvals,
        strict: Default::default(),
    };
    let heartbeat = ticker(bus.clone(), agent.clone(), token.clone());
    let mut history = vec![ChatMessage::system(&spec.system)];
    history.extend(spec.history.iter().cloned());
    history.push(ChatMessage::user(&spec.context));
    // A reviewer never writes. The tools are not there to call.
    let tools: Vec<Arc<dyn Tool>> =
        if spec.readonly { spec.tools.iter().filter(|tool| !matches!(tool.spec().name.as_str(), "write" | "edit")).cloned().collect() } else { spec.tools.clone() };
    let specs = specs(&tools);
    let stall = Duration::from_secs(spec.caps.stall_secs.max(1));
    let mut summary = RunSummary::default();
    let mut reason = String::from("done");
    let mut finished = false;
    let mut watchdog = Watchdog::default();
    // A unit with a file scope is expected to change a file. A read-only kind is not.
    let expects_change = !spec.scope.is_empty() && tools.iter().any(|tool| tool.spec().name == "write");

    for turn in 0..spec.caps.max_turns {
        summary.turns = turn + 1;
        if token.is_cancelled() {
            reason = "stopped by the boss".into();
            break;
        }
        let turn_started = Instant::now();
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
        if !acc.text.trim().is_empty() {
            summary.reply = acc.text.clone();
        }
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
        // A unit that outran its estimate stops there. The rest of the order keeps its budget.
        if let Some(cap) = spec.caps.max_charge {
            let over = (cap.credits > 0.0 && summary.charge.credits > cap.credits) || (cap.usd > 0.0 && summary.charge.usd > cap.usd);
            if over {
                watchdog.flag(&bus, &agent, "overrun", true);
                reason = format!("overran its estimate, {summary} against {cap}", summary = summary.charge);
                break;
            }
        }
        // A long think with no tool call is a model talking to itself.
        if acc.calls.is_empty() && turn_started.elapsed() >= Duration::from_secs(LONG_THINK_SECS) {
            watchdog.flag(&bus, &agent, "long think", true);
        }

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
            // No calls and no words is not an answer. Live, a thinking model
            // spent its whole output budget on reasoning, and the vendor still
            // said stop. Said as it is, so the log does not call it done.
            let mute = acc.text.trim().is_empty();
            finished = !mute;
            if mute {
                summary.reply.clear();
                reason = format!("thought for {} output tokens and said nothing", usage.output);
            }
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
                    output = run_tool(&tool_ctx, &tools, call) => Some(output),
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
                watchdog.changed(&bus, &agent);
            }
            let _ = store.save_tool_output(&call.id, &output.content);
            let seen = if output.ok { cap_end(&output.content, HISTORY_BYTES, "tool output") } else { format!("ERROR. {}", cap_end(&output.content, HISTORY_BYTES, "tool output")) };
            history.push(ChatMessage::tool(&call.id, seen));
            // The waste flags. A loop that stopped progressing stops here.
            let waste = watchdog.tool(&bus, &agent, &tool, &call.arguments.to_string(), output.ok, &output.summary).or_else(|| watchdog.step(&bus, &agent, expects_change));
            if let Some(why) = waste {
                reason = why;
                // The calls after it are not run. A tool call must always be answered.
                for rest in acc.calls.iter().skip_while(|c| c.id != call.id).skip(1) {
                    history.push(ChatMessage::tool(&rest.id, "Not run. The run was stopped for wasting steps."));
                }
                break;
            }
        }
        if token.is_cancelled() {
            reason = "stopped by the boss".into();
            break;
        }
        if reason != "done" {
            break;
        }
    }
    heartbeat.abort();
    if !finished && reason == "done" {
        reason = format!("hit the turn cap of {} without finishing", spec.caps.max_turns);
    }
    summary.reason = reason;
    summary.flags = watchdog.raised;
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

/// How long a turn with no tool call may run before it is a long think.
const LONG_THINK_SECS: u64 = 120;
/// Tool steps without a file change before the flag, and before the stop.
const QUIET_FLAG: u32 = 8;
const QUIET_STOP: u32 = 16;

/// Watches one run for waste. Kim's stop rules and the boss in Micromanage read
/// the same flags. [shelf: .agents/work-modes]
#[derive(Default)]
struct Watchdog {
    last_call: Option<(String, String)>,
    repeats: u32,
    last_error: Option<String>,
    errors: u32,
    /// Tool steps since a file last changed.
    quiet: u32,
    /// Every flag raised so far, each once.
    raised: Vec<String>,
}

impl Watchdog {
    /// A tool came back. Some returns the reason the run must stop.
    fn tool(&mut self, bus: &Bus, agent: &AgentId, tool: &str, args: &str, ok: bool, summary: &str) -> Option<String> {
        let call = (tool.to_string(), args.to_string());
        self.repeats = if self.last_call.as_ref() == Some(&call) { self.repeats + 1 } else { 1 };
        self.last_call = Some(call);
        self.flag(bus, agent, "repeated command", self.repeats >= 2);
        if self.repeats >= 3 {
            return Some(format!("ran {tool} with the same arguments {} times in a row, and nothing changed between", self.repeats));
        }
        if ok {
            self.errors = 0;
            self.last_error = None;
        } else {
            self.errors = if self.last_error.as_deref() == Some(summary) { self.errors + 1 } else { 1 };
            self.last_error = Some(summary.to_string());
            self.flag(bus, agent, "same error", self.errors >= 2);
            if self.errors >= 3 {
                return Some(format!("hit the same error {} times in a row. {summary}", self.errors));
            }
        }
        None
    }

    /// A tool step went by.
    fn step(&mut self, bus: &Bus, agent: &AgentId, expects_change: bool) -> Option<String> {
        self.quiet += 1;
        if !expects_change {
            return None;
        }
        self.flag(bus, agent, "no change", self.quiet >= QUIET_FLAG);
        (self.quiet >= QUIET_STOP).then(|| format!("took {} tool steps and no file changed", self.quiet))
    }

    /// A file changed. Everything it was counting starts over.
    fn changed(&mut self, bus: &Bus, agent: &AgentId) {
        self.quiet = 0;
        self.repeats = 0;
        self.flag(bus, agent, "no change", false);
    }

    fn flag(&mut self, bus: &Bus, agent: &AgentId, flag: &str, on: bool) {
        if on && !self.raised.iter().any(|f| f == flag) {
            self.raised.push(flag.to_string());
        }
        bus.publish(Event::Flag { agent: agent.clone(), flag: flag.into(), on });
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
/// "interrupted" for each, because a tool call must always be answered. The
/// reasoning of every earlier turn is left out, because this is a new turn.
pub fn history_from_log(store: &ShiftStore, agent: &AgentId) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::new();
    for event in store.load() {
        let mine = event.agent().is_some_and(|a| a == agent);
        match &event {
            Event::User { text, .. } if mine => out.push(ChatMessage::user(text)),
            Event::Assistant { tool_calls, .. } if mine => {
                // A new message starts a new turn. The reasoning of an earlier
                // turn stays out of it, as the vendors ask. Only a tool loop in
                // progress carries its own reasoning.
                if let Some(mut message) = ChatMessage::assistant(&event) {
                    message.reasoning_content = None;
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
    use crate::event::ToolCallRec;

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

    #[test]
    fn a_new_message_leaves_the_reasoning_of_earlier_turns_out() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), std::path::Path::new("/tmp")).unwrap();
        let kim = AgentId::from("kim");
        let say = |reasoning: &str, text: &str, calls: Vec<ToolCallRec>, stop| {
            store
                .append(&Event::Assistant { id: new_id("a"), agent: kim.clone(), model: "glm-5.4".into(), reasoning: reasoning.into(), text: text.into(), tool_calls: calls, usage: Usage::default(), stop })
                .unwrap();
        };
        store.append(&Event::User { id: "1".into(), agent: kim.clone(), text: "read the brief".into(), shown: None }).unwrap();
        say("which files", "", vec![ToolCallRec { id: "call_1".into(), tool: "read".into(), arguments: serde_json::json!({}) }], StopReason::ToolCalls);
        std::fs::create_dir_all(store.dir.join("tools")).unwrap();
        std::fs::write(store.dir.join("tools").join("call_1.txt"), "the brief").unwrap();
        say("now the answer", "{\"goal\": \"x\"}", vec![], StopReason::Stop);

        let history = history_from_log(&store, &kim);
        let roles: Vec<&str> = history.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
        // Live, GLM answered an empty turn when an old tool loop came back with its reasoning.
        assert!(history.iter().all(|m| m.reasoning_content.is_none()), "a new turn carries no old reasoning");
        assert_eq!(history[1].tool_calls.as_ref().map(Vec::len), Some(1), "the calls stay, so every result has its question");
        assert_eq!(history[2].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(history[3].content, "{\"goal\": \"x\"}");
    }

    #[test]
    fn the_watchdog_stops_a_run_that_repeats_or_fails_the_same_way() {
        let bus = Bus::new();
        let agent = AgentId::from("c-001");
        let call = |w: &mut Watchdog, args: &str, ok: bool, summary: &str| w.tool(&bus, &agent, "bash", args, ok, summary);
        let mut w = Watchdog::default();
        assert!(call(&mut w, "ls", true, "$ ls").is_none());
        assert!(call(&mut w, "ls", true, "$ ls").is_none(), "twice is a flag and not a stop");
        assert!(call(&mut w, "ls", true, "$ ls").unwrap().contains("3 times in a row"));

        // A file changed in between, so the repeat is a retest and not a loop.
        let mut w = Watchdog::default();
        call(&mut w, "cargo test", true, "ok");
        call(&mut w, "cargo test", true, "ok");
        w.changed(&bus, &agent);
        assert!(call(&mut w, "cargo test", true, "ok").is_none());

        let mut w = Watchdog::default();
        assert!(call(&mut w, "a", false, "error[E0425]").is_none());
        assert!(call(&mut w, "b", false, "error[E0425]").is_none());
        assert!(call(&mut w, "c", false, "error[E0425]").unwrap().contains("same error 3 times"));
        // A different error starts the count over.
        let mut w = Watchdog::default();
        call(&mut w, "a", false, "one");
        call(&mut w, "b", false, "one");
        assert!(call(&mut w, "c", false, "two").is_none());

        let mut w = Watchdog::default();
        for _ in 0..QUIET_STOP - 1 {
            assert!(w.step(&bus, &agent, true).is_none());
        }
        assert!(w.step(&bus, &agent, true).unwrap().contains("no file changed"));
        let mut w = Watchdog::default();
        for _ in 0..200 {
            assert!(w.step(&bus, &agent, false).is_none(), "a read-only kind is never stopped for not writing");
        }
    }
}
