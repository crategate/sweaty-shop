//! Explicit zcode JSONL rollout import. No session database is read.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use super::{scrub_text, write_atomic, MAX_EVENT_BYTES};
use crate::event::{Event, StopReason, Usage};
use crate::secrets::Secrets;
use crate::shift::{new_id, ShiftStore};

fn content(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(items) => items.iter().filter_map(|item| {
            item.get("text").or_else(|| item.get("input_text")).or_else(|| item.get("output_text")).and_then(content_text)
        }).collect::<Vec<_>>().join("\n"),
        serde_json::Value::Object(map) => ["text", "input", "output", "content"].iter().find_map(|key| map.get(*key)).map(content).unwrap_or_default(),
        _ => String::new(),
    }
}

fn content_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        other => Some(content(other)).filter(|text| !text.is_empty()),
    }
}

fn turn(value: &serde_json::Value) -> Option<(String, String, Option<String>)> {
    let payload = value.get("payload").unwrap_or(value);
    let role = payload.get("role").and_then(|v| v.as_str()).map(str::to_ascii_lowercase).or_else(|| {
        let kind = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
        kind.contains("user").then(|| "user".into()).or_else(|| kind.contains("assistant").then(|| "assistant".into()))
    })?;
    if role != "user" && role != "assistant" {
        return None;
    }
    let body = payload.get("content").or_else(|| payload.get("text")).or_else(|| payload.get("message")).map(content).unwrap_or_default();
    let at = value.get("timestamp").or_else(|| payload.get("timestamp")).and_then(|v| v.as_str()).map(str::to_string);
    (!body.trim().is_empty()).then(|| (role, body, at))
}

pub fn import(rollout: &Path, data: &Path, cwd: &Path, secrets: &Secrets) -> Result<ShiftStore> {
    if fs::metadata(rollout).map(|m| m.len()).unwrap_or(0) > MAX_EVENT_BYTES {
        bail!("{} exceeds the {} byte rollout cap", rollout.display(), MAX_EVENT_BYTES);
    }
    let file = fs::File::open(rollout).with_context(|| format!("opening selected rollout {}", rollout.display()))?;
    let store = ShiftStore::create(data, cwd)?;
    let agent = crate::AgentId::from("zcode");
    let mut turns = 0;
    let mut first = String::new();
    let mut skipped = 0;
    for line in BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            skipped += 1;
            continue;
        };
        let Some((role, body, _at)) = turn(&value) else { continue };
        let text = scrub_text(&body, secrets);
        if first.is_empty() {
            first = text.clone();
        }
        match role.as_str() {
            "user" => store.append(&Event::User { id: new_id("zcode-user"), agent: agent.clone(), text, shown: None })?,
            _ => store.append(&Event::Assistant {
                id: new_id("zcode-assistant"),
                agent: agent.clone(),
                model: "zcode-import".into(),
                reasoning: String::new(),
                text,
                tool_calls: vec![],
                usage: Usage { estimated: true, ..Usage::default() },
                stop: StopReason::Stop,
            })?,
        }
        turns += 1;
    }
    if turns == 0 {
        bail!("selected rollout has no user or assistant text records");
    }
    store.set_title(&format!("zcode: {}", first.chars().take(68).collect::<String>()))?;
    let bytes = fs::read(rollout)?;
    let source = serde_json::json!({
        "version": 1,
        "file": rollout.file_name().unwrap_or_default().to_string_lossy(),
        "sha256": format!("{:x}", Sha256::digest(bytes)),
        "turns": turns,
        "corrupt_lines": skipped,
    });
    write_atomic(&store.dir.join("zcode-import.json"), &format!("{}\n", serde_json::to_string_pretty(&source)?))?;
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_rollout_is_scrubbed_and_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        fs::write(&rollout, concat!(
            "{\"timestamp\":\"2026-12-12T00:00:00Z\",\"type\":\"record_item\",\"payload\":{\"type\":\"user_message\",\"content\":[{\"type\":\"input_text\",\"text\":\"Use JSONL known-secret-value\"}]}}\n",
            "{\"payload\":{\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Imported\"}]}}\n",
            "not json\n"
        )).unwrap();
        let secrets = Secrets::for_test(&[("KEY", "known-secret-value")]);
        let store = import(&rollout, &dir.path().join("data"), Path::new("/tmp/project"), &secrets).unwrap();
        assert_eq!(store.load().len(), 2);
        assert!(!fs::read_to_string(store.dir.join("events.jsonl")).unwrap().contains("known-secret-value"));
        assert!(store.meta().unwrap().title.starts_with("zcode: Use JSONL"));
    }
}
