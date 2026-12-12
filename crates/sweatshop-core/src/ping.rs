//! `models ping`. One live call per model and one to Jev. Proves the wire
//! before anything is built on it. [shelf: skills/verification-before-completion]

use std::collections::BTreeMap;
use std::time::Instant;

use serde::Serialize;

use crate::catalog::{Model, Provider};
use crate::ctx::AppCtx;
use crate::event::{Charge, StopReason, Usage};
use crate::provider::openai::{build_body, collect, stream};
use crate::provider::{ChatMessage, ProviderError, ToolSpec};

#[derive(Clone, Debug, Serialize)]
pub struct PingReport {
    pub model: String,
    pub provider: String,
    pub ok: bool,
    pub error: Option<String>,
    pub ms_first: Option<u128>,
    pub ms_total: u128,
    pub usage: Option<Usage>,
    pub charge: Option<Charge>,
    /// Dollars left on a pay as you go provider.
    pub balance: Option<f64>,
    pub reasoning_chars: usize,
    pub text: String,
    pub stop: Option<StopReason>,
    /// Did a tool call round trip. None when not tested.
    pub tool_calls_ok: Option<bool>,
}

impl PingReport {
    fn blank(model: &str, provider: &str) -> Self {
        PingReport {
            model: model.into(),
            provider: provider.into(),
            ok: false,
            error: None,
            ms_first: None,
            ms_total: 0,
            usage: None,
            charge: None,
            balance: None,
            reasoning_chars: 0,
            text: String::new(),
            stop: None,
            tool_calls_ok: None,
        }
    }
}

async fn one_turn(
    ctx: &AppCtx,
    report: &mut PingReport,
    model: &Model,
    provider: &Provider,
    key: Option<crate::secrets::Secret>,
    effort: &str,
    messages: Vec<ChatMessage>,
    tools: Vec<ToolSpec>,
) -> Result<crate::provider::openai::TurnAcc, ProviderError> {
    let body = build_body(model, &messages, &tools, effort, 512);
    let start = Instant::now();
    let mut first = None;
    let result = collect(
        stream(ctx.llm.clone(), &provider.base_url, key, &ctx.cfg.web.user_agent, body),
        |_| {
            if first.is_none() {
                first = Some(start.elapsed());
            }
        },
    )
    .await;
    report.ms_first = first.map(|d| d.as_millis());
    report.ms_total = start.elapsed().as_millis();
    let (acc, stop) = result?;
    report.stop = Some(stop);
    report.reasoning_chars = acc.reasoning.chars().count();
    report.text = acc.text.chars().take(80).collect();
    report.usage = acc.usage.or(Some(estimate(&messages, acc.reasoning.len() + acc.text.len())));
    Ok(acc)
}

/// When a provider returns no usage, estimate and say so.
fn estimate(messages: &[ChatMessage], out_chars: usize) -> Usage {
    let input: usize = messages.iter().map(|m| m.content.chars().count() / 4).sum();
    Usage { input: input as u64, cached: 0, output: (out_chars / 4) as u64, estimated: true }
}

pub async fn ping_model(ctx: &AppCtx, model_id: &str) -> PingReport {
    let Some(model) = ctx.catalog.model(model_id) else {
        let mut r = PingReport::blank(model_id, "?");
        r.error = Some("not in models.toml".into());
        return r;
    };
    let Some(provider) = ctx.catalog.provider_of(model) else {
        let mut r = PingReport::blank(model_id, "?");
        r.error = Some(format!("provider {} is not in models.toml", model.provider));
        return r;
    };
    let mut report = PingReport::blank(model_id, &provider.id);
    let key = ctx.key_for(provider);
    if !provider.api_key_env.is_empty() && key.is_none() {
        report.error = Some(format!("no key. Set {} in ~/.config/llm/api-keys.env", provider.api_key_env));
        return report;
    }
    if let Ok(Some(balance)) = ctx.catalog.balance(&ctx.http, provider, key.as_ref()).await {
        report.balance = Some(balance);
        if balance <= 0.0 {
            report.error =
                Some(format!("balance is ${balance:.2} on {}. Top up the account, or use a key with credit behind it", provider.label));
            return report;
        }
    }
    // the cheapest effort that proves the wire
    let effort = if model.efforts.contains(&"low".to_string()) { "low" } else { &model.efforts[0] };
    let messages = vec![
        ChatMessage::system("You are a connectivity check. Follow the instruction exactly."),
        ChatMessage::user("Reply with exactly the word OK and nothing else."),
    ];
    let acc = match one_turn(ctx, &mut report, model, provider, key.clone(), effort, messages, vec![]).await {
        Ok(acc) => acc,
        Err(e) => {
            report.error = Some(ctx.redact(&e.to_string()));
            return report;
        }
    };
    report.text = acc.text.chars().take(80).collect();

    // second call, does a tool call round trip
    let echo = ToolSpec::new("echo", "Echoes its text back.", serde_json::json!({
        "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"]
    }));
    let messages = vec![
        ChatMessage::system("You are a connectivity check. Use the tool you are given."),
        ChatMessage::user("Call the echo tool with the text ping. Do not reply in words."),
    ];
    let mut tool_report = PingReport::blank(model_id, &provider.id);
    match one_turn(ctx, &mut tool_report, model, provider, key, effort, messages, vec![echo]).await {
        Ok(acc) => {
            report.tool_calls_ok = Some(acc.calls.iter().any(|c| c.tool == "echo"));
            report.usage = merge(report.usage, tool_report.usage);
        }
        Err(e) => {
            report.tool_calls_ok = Some(false);
            report.error = Some(format!("text ok, tools failed. {}", ctx.redact(&e.to_string())));
        }
    }
    report.charge = report.usage.map(|u| ctx.catalog.charge(model_id, &u, chrono::Utc::now()));
    report.ok = true;
    report
}

fn merge(a: Option<Usage>, b: Option<Usage>) -> Option<Usage> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Usage {
            input: a.input + b.input,
            cached: a.cached + b.cached,
            output: a.output + b.output,
            estimated: a.estimated || b.estimated,
        }),
        (Some(a), None) => Some(a),
        (None, b) => b,
    }
}

/// One call that proves three things at once. The answer to a real yes or no
/// question proves the judgment. A planted credential proves the scrubber ran
/// before anything left this machine. A choice question proves the second
/// question type.
pub async fn ping_jev(ctx: &AppCtx) -> PingReport {
    let mut r = PingReport::blank(&ctx.cfg.jev.model, "jev");
    let start = Instant::now();
    let state = "cargo test finished. test result: ok. 32 passed, 0 failed.\nZAI_API_KEY=abc123456789";
    let questions = BTreeMap::from([
        ("failing".to_string(), crate::jev::Question::noul("Did any test in this build log fail?")),
        (
            "tool".to_string(),
            crate::jev::Question::choice(
                "Which program printed this log?",
                vec![("cargo".into(), "Rust build and test runner".into()), ("git".into(), "Version control".into())],
            ),
        ),
    ]);
    match ctx.jev.ask(state, &questions).await {
        Ok((answers, report)) => {
            r.ms_total = start.elapsed().as_millis();
            r.ms_first = Some(r.ms_total);
            let failing = answers.get("failing").and_then(|a| a.noul);
            let tool = answers.get("tool").and_then(|a| a.choice.clone());
            let findings = report.findings.len();
            r.text = format!("failed? {failing:?}, tool {tool:?}, scrub findings {findings}");
            let judged = failing.is_some_and(|p| p < 0.5) && tool.as_deref() == Some("cargo");
            r.ok = judged && findings == 1;
            if !r.ok {
                r.error = Some(format!("unexpected answer. {}", r.text));
            }
        }
        Err(e) => r.error = Some(e.to_string()),
    }
    r
}

pub fn print(reports: &[PingReport]) {
    for r in reports {
        let mark = if r.ok { "ok  " } else { "FAIL" };
        println!("{mark} {:<22} {:<8} {:>6} ms", r.model, r.provider, r.ms_total);
        if let Some(e) = &r.error {
            println!("       {}", e.replace('\n', " "));
        }
        if let Some(b) = r.balance {
            println!("       balance ${b:.2}");
        }
        if r.ok {
            let first = r.ms_first.map(|m| m.to_string()).unwrap_or_else(|| "?".into());
            println!("       first byte {first} ms, reasoning {} chars, reply {:?}", r.reasoning_chars, r.text.trim());
            if let Some(u) = r.usage {
                let est = if u.estimated { " estimated" } else { "" };
                println!("       tokens in {} (cached {}) out {}{est}", u.input, u.cached, u.output);
            }
            if let Some(c) = r.charge {
                println!("       cost {c}");
            }
            if let Some(t) = r.tool_calls_ok {
                println!("       tool calls {}", if t { "ok" } else { "FAILED" });
            }
        }
    }
}
