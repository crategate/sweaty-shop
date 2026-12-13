//! Budget. The usage ledger lands first, because every later piece reads it.
//! Estimates and the Budget Card are built on top. [shelf: sweaty-shop/manual/budget]

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::config::Paths;
use crate::catalog::Catalog;
use crate::event::{Charge, Usage};
use crate::router::Outcome;
use crate::workorder::Priced;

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

    /// The oldest record written since a moment. It is the first to stop counting.
    pub fn oldest_since(&self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.since(start).into_iter().filter_map(|r| r.ts.parse::<DateTime<Utc>>().ok()).min()
    }

    /// Credits and dollars each provider spent since a moment.
    pub fn window(&self, start: DateTime<Utc>) -> HashMap<String, Charge> {
        self.spend_since(start)
    }

    fn read(&self, path: &Path) -> Vec<Record> {
        let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

/// A rolling window and what is left of it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub used: f64,
    pub quota: f64,
    /// When the oldest spend inside the window stops counting.
    pub frees: Option<DateTime<Utc>>,
}

impl Window {
    /// The share of the quota an estimate would take, on top of what is used.
    pub fn percent(&self, extra: f64) -> f64 {
        if self.quota <= 0.0 {
            return 0.0;
        }
        (self.used + extra) / self.quota * 100.0
    }

    pub fn left(&self) -> f64 {
        (self.quota - self.used).max(0.0)
    }
}

/// One subscription's two windows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Windows {
    pub provider: String,
    pub five_hour: Window,
    /// None on a plan with no weekly window.
    pub weekly: Option<Window>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelLine {
    pub model: String,
    pub credits: f64,
    pub usd: f64,
}

/// Everything the boss needs to approve a spend, and nothing else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub credits: f64,
    /// Dollars on pay as you go models. Kept apart from credits. One is never turned into the other.
    pub usd: f64,
    pub per_model: Vec<ModelLine>,
    pub windows: Vec<Windows>,
    /// The same plan at the off peak price.
    pub night_credits: f64,
    /// Units that would not fit the window that is left. They wait for it to free up.
    pub pauses: Vec<String>,
}

/// Price every line of an order. One line is one model run, a unit's work or
/// one of the gates on it. The windows fill in the order the lines are listed.
pub fn card(lines: &[Priced], catalog: &Catalog, ledger: &UsageLedger, at: DateTime<Utc>) -> Card {
    let mut per_model: Vec<ModelLine> = Vec::new();
    let mut credits = 0.0;
    let mut usd = 0.0;
    let mut night = 0.0;
    let mut pauses = Vec::new();
    let mut running: HashMap<String, f64> = HashMap::new();
    for line in lines {
        let pick = &line.pick;
        credits += pick.charge.credits;
        usd += pick.charge.usd;
        match per_model.iter_mut().find(|l| l.model == pick.model) {
            Some(found) => {
                found.credits += pick.charge.credits;
                found.usd += pick.charge.usd;
            }
            None => per_model.push(ModelLine { model: pick.model.clone(), credits: pick.charge.credits, usd: pick.charge.usd }),
        }
        let mut waits = false;
        if let Some(provider) = catalog.model(&pick.model).and_then(|m| catalog.provider_of(m)) {
            // Off peak is a share of the price. What the factor is now undoes itself.
            if let Some(rule) = &provider.off_peak {
                let now = catalog.price_factor(provider, at);
                night += pick.charge.credits / now * rule.discount;
            }
            let spent = running.entry(provider.id.clone()).or_insert(0.0);
            *spent += pick.charge.credits;
            let quota = catalog.quota(provider).map(|q| q.five_hour).unwrap_or(0.0);
            let used = ledger.spend_since(at - Duration::hours(5)).get(&provider.id).copied().unwrap_or_default().credits;
            // A run that would pass the end of the window waits for it.
            waits = quota > 0.0 && used + *spent > quota;
        }
        if waits && pauses.last() != Some(&line.unit) {
            pauses.push(line.unit.clone());
        }
    }
    let mut windows = Vec::new();
    for provider in &catalog.providers {
        let Some(quota) = catalog.quota(provider) else { continue };
        let five_used = ledger.spend_since(at - Duration::hours(5)).get(&provider.id).copied().unwrap_or_default().credits;
        let week_used = ledger.spend_since(at - Duration::days(7)).get(&provider.id).copied().unwrap_or_default().credits;
        windows.push(Windows {
            provider: provider.id.clone(),
            five_hour: Window { used: five_used, quota: quota.five_hour, frees: ledger.oldest_since(at - Duration::hours(5)).map(|t| t + Duration::hours(5)) },
            weekly: (quota.weekly > 0.0).then(|| Window { used: week_used, quota: quota.weekly, frees: ledger.oldest_since(at - Duration::days(7)).map(|t| t + Duration::days(7)) }),
        });
    }
    Card { credits, usd, per_model, windows, night_credits: night, pauses }
}

/// One line per finished unit. The record the router and Ji-woo's reports read.
pub struct ResultsLedger {
    path: std::path::PathBuf,
    writer: Mutex<Option<File>>,
}

impl ResultsLedger {
    pub fn open(paths: &crate::config::Paths) -> Result<Self> {
        let path = paths.ledger_log();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let file = OpenOptions::new().create(true).append(true).open(&path).with_context(|| format!("opening {}", path.display()))?;
        Ok(ResultsLedger { path, writer: Mutex::new(Some(file)) })
    }

    pub fn append(&self, outcome: &Outcome) {
        let Ok(mut line) = serde_json::to_vec(outcome) else { return };
        line.push(b'\n');
        if let Ok(mut guard) = self.writer.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = file.write_all(&line);
            }
        }
    }

    /// Every finished unit. A corrupt line is skipped.
    pub fn all(&self) -> Vec<Outcome> {
        let Ok(text) = std::fs::read_to_string(&self.path) else { return Vec::new() };
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::Pick;
    use crate::workorder::Stage;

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

    fn usage(input: u64, output: u64) -> Usage {
        Usage { input, cached: input / 5, output, estimated: false }
    }

    #[test]
    fn a_window_says_its_share_and_what_is_left() {
        let at: DateTime<Utc> = "2026-12-14T08:00:00Z".parse().unwrap();
        let window = Window { used: 1_000.0, quota: 12_000.0, frees: Some(at) };
        assert!((window.percent(867.0) - 15.56).abs() < 0.01, "{}", window.percent(867.0));
        assert_eq!(window.left(), 11_000.0);
        assert_eq!(Window { used: 20.0, quota: 10.0, frees: None }.left(), 0.0, "past the quota is nothing left, never a negative");
    }

    #[test]
    fn the_card_prices_the_worked_example_and_names_what_waits() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::config::Paths { data_dir: dir.path().to_path_buf(), ..crate::config::Paths::detect() };
        let ledger = UsageLedger::open(&paths).unwrap();
        let catalog = Catalog::load(&paths).unwrap();
        let at: DateTime<Utc> = "2026-12-14T08:00:00Z".parse().unwrap();
        let line = |n: usize| Priced {
            unit: format!("unit-{n}"),
            stage: Stage::Work,
            who: String::new(),
            pick: Pick { model: "glm-5.4".into(), effort: "high".into(), pass: 0.85, usage: usage(25_000, 1_500), charge: Charge::credits(14.45), flags: vec![] },
        };
        let lines: Vec<Priced> = (0..60).map(line).collect();
        let priced = card(&lines, &catalog, &ledger, at);
        assert!((priced.credits - 867.0).abs() < 1e-6, "{}", priced.credits);
        assert_eq!(priced.usd, 0.0, "no dollars on a subscription");
        assert_eq!(priced.per_model.len(), 1);
        assert!((priced.windows[0].five_hour.percent(priced.credits) - 7.2).abs() < 0.1, "{}", priced.windows[0].five_hour.percent(priced.credits));
        assert!(priced.pauses.is_empty(), "it all fits an empty window. {:?}", priced.pauses);
        // The example is priced inside the peak. The night shift is half of it.
        assert!((priced.night_credits - 433.5).abs() < 1e-6, "{}", priced.night_credits);

        // Three thousand units do not fit, and the ones past the end wait.
        let many: Vec<Priced> = (0..3_000).map(line).collect();
        let priced = card(&many, &catalog, &ledger, at);
        assert_eq!(priced.pauses.first().map(String::as_str), Some("unit-830"), "{:?}", priced.pauses.first());
        assert_eq!(priced.pauses.len(), 3_000 - 830);

        // A unit's gates are lines too. Two more on one unit make three lines and one pause.
        let mut three = vec![line(0)];
        three.extend((1..3).map(|_| Priced { unit: "unit-0".into(), stage: Stage::Lead, who: "grace".into(), pick: lines[0].pick.clone() }));
        let priced = card(&three, &catalog, &ledger, at);
        assert!((priced.credits - 43.35).abs() < 1e-6, "{}", priced.credits);
        assert_eq!(priced.per_model.len(), 1, "one model, counted once. {:?}", priced.per_model);
    }

    #[test]
    fn a_results_ledger_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::config::Paths { data_dir: dir.path().to_path_buf(), ..crate::config::Paths::detect() };
        let results = ResultsLedger::open(&paths).unwrap();
        assert!(results.all().is_empty());
        results.append(&Outcome { ts: "2026-12-14T08:00:00Z".into(), shift: "s".into(), unit: "u".into(), kind: "code".into(), model: "glm-5.4".into(), effort: "high".into(), usage: usage(100, 10), charge: Charge::credits(1.0), persona: 0.0, check_kind: "command".into(), attempt: 1, passed: true });
        assert_eq!(results.all().len(), 1);
        assert!(results.all()[0].passed);
    }
}
