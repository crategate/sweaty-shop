//! Measured candidates for replacing repeated judgments with deterministic work.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::router::Outcome;
use crate::shift::ShiftStore;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Metrics {
    pub outcomes: usize,
    pub first_pass: usize,
    pub judged_checks: usize,
    pub credits: f64,
    pub questions: usize,
    pub unresolved_questions: usize,
    pub jev_calls: usize,
    pub jev_cache_hits: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    pub kind: String,
    pub observation: String,
    pub evidence: Vec<String>,
    pub observations: usize,
    pub expected_saving: String,
    pub failure_risk: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Report {
    pub metrics: Metrics,
    pub proposals: Vec<Proposal>,
}

fn jsonl<T: serde::de::DeserializeOwned>(path: &Path) -> Vec<T> {
    fs::read_to_string(path).ok().into_iter().flat_map(|text| text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect::<Vec<_>>()).collect()
}

pub fn report(data: &Path) -> Result<Report> {
    let outcomes: Vec<Outcome> = jsonl(&data.join("ledger.jsonl"));
    let mut report = Report::default();
    report.metrics.outcomes = outcomes.len();
    report.metrics.first_pass = outcomes.iter().filter(|row| row.passed && row.attempt <= 1).count();
    report.metrics.judged_checks = outcomes.iter().filter(|row| row.check_kind == "judged").count();
    report.metrics.credits = outcomes.iter().map(|row| row.charge.credits).sum();

    let mut judgments: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut notes: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut unresolved: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    for meta in ShiftStore::list(data) {
        let store = ShiftStore::open(data, &meta.id)?;
        let mut resolved = BTreeSet::new();
        let mut asked = BTreeMap::new();
        let events = store.load();
        for event in events.iter().cloned() {
            match event {
                Event::Jev { cached, records, .. } => {
                    report.metrics.jev_calls += 1;
                    report.metrics.jev_cache_hits += usize::from(cached);
                    for record in records {
                        let entry = judgments.entry(record.question).or_default();
                        entry.0 += 1;
                        if entry.1.len() < 8 {
                            entry.1.push(format!("{}#jev-{}", meta.id, entry.0));
                        }
                    }
                }
                Event::Question { id, ask, .. } => {
                    report.metrics.questions += 1;
                    asked.insert(id, ask);
                }
                Event::QuestionResolved { id, .. } => {
                    resolved.insert(id);
                }
                Event::Assistant { text, .. } => {
                    for line in text.lines().filter_map(|line| line.trim().strip_prefix("NOTES:")) {
                        let entry = notes.entry(line.trim().to_string()).or_default();
                        entry.0 += 1;
                        if entry.1.len() < 8 {
                            entry.1.push(format!("{}#notes-{}", meta.id, entry.0));
                        }
                    }
                }
                _ => {}
            }
        }
        for (id, ask) in asked.into_iter().filter(|(id, _)| !resolved.contains(id)) {
            report.metrics.unresolved_questions += 1;
            let entry = unresolved.entry(ask).or_default();
            entry.0 += 1;
            if entry.1.len() < 8 {
                entry.1.push(format!("{}#{id}", meta.id));
            }
        }
    }

    for (question, (count, evidence)) in judgments {
        if count >= 3 {
            report.proposals.push(Proposal {
                kind: "rule_or_script".into(),
                observation: question,
                evidence,
                observations: count,
                expected_saving: "Replace repeated Jev calls with one parser, rule, or fixture; measure avoided judgment calls.".into(),
                failure_risk: "A narrow rule can miss context. Shadow the judgment before promotion.".into(),
                status: "proposed".into(),
            });
        }
    }
    for (note, (count, evidence)) in notes {
        if count >= 3 {
            report.proposals.push(Proposal {
                kind: "template_or_workflow".into(),
                observation: note,
                evidence,
                observations: count,
                expected_saving: "Remove repeated setup or clarification tokens and first-pass failures.".into(),
                failure_risk: "A template can hide required task-specific context. Keep named overrides.".into(),
                status: "proposed".into(),
            });
        }
    }
    for (question, (count, evidence)) in unresolved {
        if count >= 3 {
            report.proposals.push(Proposal {
                kind: "context_contract".into(),
                observation: format!("Repeated question: {question}"),
                evidence,
                observations: count,
                expected_saving: "Answer once in a named unit context field or project fact instead of every run.".into(),
                failure_risk: "A stale default can silently steer work. Keep source and review date.".into(),
                status: "proposed".into(),
            });
        }
    }
    report.proposals.sort_by(|a, b| a.observation.cmp(&b.observation));
    Ok(report)
}

pub fn markdown(report: &Report) -> String {
    let m = &report.metrics;
    let pass = if m.outcomes == 0 { 0.0 } else { 100.0 * m.first_pass as f64 / m.outcomes as f64 };
    let judged = if m.outcomes == 0 { 0.0 } else { 100.0 * m.judged_checks as f64 / m.outcomes as f64 };
    let credits = if m.first_pass == 0 { 0.0 } else { m.credits / m.first_pass as f64 };
    let mut out = format!("# Determinism report\n\n- outcomes: {}\n- first-attempt pass rate: {pass:.1}%\n- judged-check share: {judged:.1}%\n- credits per first-attempt pass: {credits:.3}\n- questions: {}, unresolved: {}\n- Jev calls: {}, cache hits: {}\n\n", m.outcomes, m.questions, m.unresolved_questions, m.jev_calls, m.jev_cache_hits);
    out.push_str("## Proposals\n\nEvidence threshold: three matching observations. Nothing here promotes itself.\n\n");
    for proposal in &report.proposals {
        out.push_str(&format!("### {}\n\n- kind: {}\n- observations: {}\n- evidence: {}\n- expected saving: {}\n- failure risk: {}\n- status: {}\n\n", proposal.observation, proposal.kind, proposal.observations, proposal.evidence.join(", "), proposal.expected_saving, proposal.failure_risk, proposal.status));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{JevRecord, Usage};

    #[test]
    fn three_observations_propose_and_two_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp/project")).unwrap();
        for index in 0..3 {
            store.append(&Event::Jev { agent: "c-001".into(), questions: 1, ms: 1, cached: index == 2, records: vec![JevRecord { question: "Is this check deterministic?".into(), outcome: Some(0.9), confidence: Some(0.8) }], content_hash: "hash".into(), unit_kind: "code".into(), charge: None }).unwrap();
            store.append(&Event::Assistant { id: format!("a{index}"), agent: "c-001".into(), model: "test".into(), reasoning: String::new(), text: "NOTES: Name the test folder in the card".into(), tool_calls: vec![], usage: Usage::default(), stop: crate::event::StopReason::Stop }).unwrap();
        }
        let outcomes = [
            Outcome { ts: "now".into(), shift: store.id.clone(), unit: "a".into(), kind: "code".into(), model: "test".into(), effort: "high".into(), usage: Default::default(), charge: crate::event::Charge::credits(2.0), persona: 0.0, check_kind: "command".into(), attempt: 1, passed: true },
            Outcome { ts: "now".into(), shift: store.id.clone(), unit: "b".into(), kind: "code".into(), model: "test".into(), effort: "high".into(), usage: Default::default(), charge: crate::event::Charge::credits(3.0), persona: 0.0, check_kind: "judged".into(), attempt: 2, passed: true },
        ];
        fs::write(dir.path().join("ledger.jsonl"), outcomes.iter().map(|outcome| format!("{}\n", serde_json::to_string(outcome).unwrap())).collect::<String>()).unwrap();
        let got = report(dir.path()).unwrap();
        assert_eq!(got.proposals.len(), 2);
        assert!(got.proposals.iter().all(|proposal| proposal.status == "proposed" && proposal.observations >= 3));
        assert_eq!(got.metrics.jev_cache_hits, 1);
        assert_eq!(got.metrics.first_pass, 1);
        assert_eq!(got.metrics.judged_checks, 1);
        assert!(markdown(&got).contains("three matching observations"));
        let old: Event = serde_json::from_str(r#"{"t":"jev","agent":"c-001","questions":1,"ms":2,"cached":false}"#).unwrap();
        assert!(matches!(old, Event::Jev { ref records, ref content_hash, .. } if records.is_empty() && content_hash.is_empty()));
        let old_outcome: Outcome = serde_json::from_str(&serde_json::to_string(&outcomes[0]).unwrap().replace(r#","check_kind":"command","attempt":1"#, "")).unwrap();
        assert_eq!(old_outcome.attempt, 1);
        assert!(old_outcome.check_kind.is_empty());

        let two = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(two.path(), Path::new("/tmp/project")).unwrap();
        for index in 0..2 {
            store.append(&Event::Jev { agent: "c-001".into(), questions: 1, ms: 1, cached: false, records: vec![JevRecord { question: "Repeat me".into(), outcome: None, confidence: None }], content_hash: format!("hash{index}"), unit_kind: String::new(), charge: None }).unwrap();
        }
        assert!(report(two.path()).unwrap().proposals.is_empty());
    }
}
