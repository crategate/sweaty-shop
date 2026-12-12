//! Budget. The usage ledger lands first, because every later piece reads it.
//! Estimates and the Budget Card are built on top. [shelf: .agents/budget]

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::Paths;
use crate::event::{Charge, Usage};

/// One model call. The record every window and every report is computed from.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub ts: String,
    pub shift: String,
    pub agent: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub usage: Usage,
    pub charge: Charge,
}

pub struct UsageLedger {
    path: std::path::PathBuf,
    writer: Mutex<Option<File>>,
}

impl UsageLedger {
    pub fn open(paths: &Paths) -> Result<Self> {
        let path = paths.usage_log();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let file = OpenOptions::new().create(true).append(true).open(&path).with_context(|| format!("opening {}", path.display()))?;
        Ok(UsageLedger { path, writer: Mutex::new(Some(file)) })
    }

    pub fn append(&self, record: &Record) {
        let Ok(mut line) = serde_json::to_vec(record) else { return };
        line.push(b'\n');
        if let Ok(mut guard) = self.writer.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = file.write_all(&line);
            }
        }
    }

    /// Every record written since a moment. A corrupt line is skipped.
    pub fn since(&self, start: DateTime<Utc>) -> Vec<Record> {
        self.read(&self.path).into_iter().filter(|r| r.ts.parse::<DateTime<Utc>>().is_ok_and(|t| t >= start)).collect()
    }

    /// Spend per provider since a moment.
    pub fn spend_since(&self, start: DateTime<Utc>) -> HashMap<String, Charge> {
        let mut out: HashMap<String, Charge> = HashMap::new();
        for record in self.since(start) {
            *out.entry(record.provider).or_default() += record.charge;
        }
        out
    }

    fn read(&self, path: &Path) -> Vec<Record> {
        let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> (tempfile::TempDir, UsageLedger, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.jsonl");
        let file = OpenOptions::new().create(true).append(true).open(&path).unwrap();
        (dir, UsageLedger { path: path.clone(), writer: Mutex::new(Some(file)) }, path)
    }

    fn record(ts: &str, provider: &str, credits: f64, usd: f64) -> Record {
        Record {
            ts: ts.into(),
            shift: "shift-1".into(),
            agent: "c-001".into(),
            provider: provider.into(),
            model: "m".into(),
            effort: "high".into(),
            usage: Usage { input: 1000, cached: 0, output: 100, estimated: false },
            charge: Charge { credits, usd },
        }
    }

    #[test]
    fn a_ledger_round_trips_and_sums_per_provider() {
        let (_dir, ledger, path) = ledger();
        ledger.append(&record("2026-12-11T10:00:00Z", "zai", 1.5, 0.0));
        ledger.append(&record("2026-12-11T11:00:00Z", "zai", 2.0, 0.0));
        ledger.append(&record("2026-12-11T11:30:00Z", "kimi", 0.0, 0.42));
        std::fs::write(&path, format!("{}\nnot json\n", std::fs::read_to_string(&path).unwrap())).unwrap();

        let start = "2026-12-11T10:30:00Z".parse().unwrap();
        let spend = ledger.spend_since(start);
        assert_eq!(spend["zai"], Charge::credits(2.0), "only the records inside the window");
        assert_eq!(spend["kimi"].usd, 0.42);
        assert_eq!(ledger.since(start).len(), 2, "a corrupt line never takes the ledger down");
    }
}
