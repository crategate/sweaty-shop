//! Deterministic monthly journals, generated from shift digests.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Local, Utc};

use super::{cap, one_line, write_atomic, Digest, ShiftStore};
use crate::secrets::Secrets;

const BODY_MAX: usize = 5_400;

#[derive(Clone)]
struct Entry {
    digest: Digest,
    stamp: Option<DateTime<Local>>,
}

pub fn roll_shift(store: &ShiftStore, shelf: &Path, secrets: &Secrets, book: &str) -> Result<Vec<PathBuf>> {
    let current = store.meta();
    let cwd = current.as_ref().map(|m| m.cwd.clone()).unwrap_or_default();
    let month = current.as_ref().and_then(|m| stamp(&m.created)).map(|at| at.format("%Y-%m").to_string()).unwrap_or_else(|| "unknown".into());
    let mut entries = Vec::new();
    for meta in ShiftStore::list(&store.dir.parent().and_then(Path::parent).unwrap_or(&store.dir)) {
        if meta.cwd != cwd {
            continue;
        }
        let other = ShiftStore::open(store.dir.parent().and_then(Path::parent).unwrap_or(&store.dir), &meta.id)?;
        let stamp = stamp(&meta.created);
        if stamp.as_ref().map(|at| at.format("%Y-%m").to_string()).unwrap_or_else(|| "unknown".into()) != month {
            continue;
        }
        entries.push(Entry { digest: super::build_digest(&other, secrets)?, stamp });
    }
    if entries.is_empty() {
        entries.push(Entry { digest: super::build_digest(store, secrets)?, stamp: current.and_then(|m| stamp(&m.created)) });
    }
    entries.sort_by(|a, b| a.digest.created.cmp(&b.digest.created).then(a.digest.shift.cmp(&b.digest.shift)));
    write_month(shelf, book, &month, &entries)
}

fn stamp(created: &str) -> Option<DateTime<Local>> {
    created.parse::<DateTime<Utc>>().ok().map(|at| at.with_timezone(&Local))
}

fn private(shelf: &Path, book: &str) -> bool {
    fs::read_to_string(shelf.join(book).join("README.md")).ok().is_some_and(|text| text.lines().any(|line| line.trim() == "audience: private"))
}

fn summary(digest: &Digest) -> Vec<String> {
    let mut lines = vec![
        format!("- asked   {}", one_line(if digest.objective.is_empty() { "nothing" } else { &digest.objective }, 140)),
        format!("- where   {}", one_line(&digest.cwd, 80)),
    ];
    if !digest.completed.is_empty() || !digest.pending.is_empty() {
        lines.push(format!("- order   {} completed, {} pending", digest.completed.len(), digest.pending.len()));
    }
    lines.push(format!("- cost    {:.3} credits and ${:.4}", digest.costs.credits, digest.costs.usd));
    if !digest.files.is_empty() {
        lines.push(format!("- files   {}", digest.files.len()));
    }
    let resolved = digest.questions.iter().filter(|q| q.answer.is_some()).count();
    let notes = digest.decisions.iter().filter(|item| item.text.starts_with("Friction noted by")).count();
    let mut flags = Vec::new();
    if !digest.questions.is_empty() {
        flags.push(format!("{} raised, {} resolved", digest.questions.len(), resolved));
    }
    if notes > 0 {
        flags.push(format!("{notes} NOTES lines"));
    }
    if digest.corrupt_lines > 0 {
        flags.push(format!("{} corrupt log lines skipped", digest.corrupt_lines));
    }
    if !flags.is_empty() {
        lines.push(format!("- flags   {}", flags.join(", ")));
    }
    lines
}

fn box_text(book: &str, audience: &str, title: &str, description: &str, body: &str) -> String {
    format!(
        "---\nname: journal-{}\ndescription: {}\ninject: never\nbook: {}\nchapter: journal\naudience: {}\ngenerated_by: sweatshop memory\n---\n\n# {}\n\nWritten from shift logs by `sweatshop memory roll`. Nothing here is edited by hand. One entry a shift, oldest first. Raw events and digests stay in the shift folder.\n\n{}",
        title.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "-").trim_matches('-'), description, book, audience, title, body
    )
}

fn write_month(shelf: &Path, book: &str, month: &str, entries: &[Entry]) -> Result<Vec<PathBuf>> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut used = 0;
    for entry in entries {
        let head = entry.stamp.as_ref().map(|at| at.format("%Y-%m-%d %a %H:%M").to_string()).unwrap_or_else(|| "unknown".into());
        let text = format!("## {}  {}\n{}\n\n", head, entry.digest.shift, summary(&entry.digest).join("\n"));
        if parts.last().is_some_and(|_| used + text.len() + 320 > BODY_MAX) {
            parts.push(Vec::new());
            used = 0;
        }
        if parts.is_empty() {
            parts.push(Vec::new());
        }
        parts.last_mut().unwrap().push(text.clone());
        used += text.len();
    }
    let audience = if private(shelf, book) { "private" } else { "shop" };
    let folder = shelf.join(book).join("journal");
    let mut files = Vec::new();
    let mut names = BTreeMap::new();
    for (index, part) in parts.iter().enumerate() {
        let number = index + 1;
        let name = if parts.len() > 1 { format!("{month}--part-{number:02}.md") } else { format!("{month}.md") };
        let title = if parts.len() > 1 { format!("Journal, {month}, part {number}") } else { format!("Journal, {month}") };
        let description = cap(&format!("{book} shifts for {month}. Requests, verified work, unresolved work, questions, and spend. Use when a task needs this history."), 300);
        let path = folder.join(&name);
        write_atomic(&path, &box_text(book, audience, &title, &description, &part.join("")))?;
        files.push(path);
        names.insert(name.clone(), format!("- [{title}]({name}): {} shift{}.", part.len(), if part.len() == 1 { "" } else { "s" }));
    }
    for path in fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path()) {
        let generated = path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
            (name.starts_with(&format!("{month}--part-")) || name == format!("{month}.md")) && name.ends_with(".md")
        });
        if generated && !names.contains_key(path.file_name().unwrap().to_str().unwrap()) {
            fs::remove_file(&path)?;
        }
    }
    let notes = folder.join("notes.md");
    if !notes.exists() {
        write_atomic(&notes, "---\nname: journal-notes\ndescription: Hand-written session notes from any harness. Read at closeout when generated journals are insufficient.\ninject: never\n---\n\n# Session Notes\n\nOne line a session, oldest first. A session that taught nothing writes nothing.\n\n## Notes\n")?;
    }
    let mut map = format!("---\nbook: {book}\nchapter: journal\naudience: {audience}\ngenerated_by: sweatshop memory\n---\n\n# journal\n\nGenerated engineering logs. Search or read on demand; never inject a whole journal. Open a digest or raw shift only for specific evidence.\n\n## Pieces\n\n");
    for (_, row) in names.iter().rev() {
        map.push_str(row);
        map.push('\n');
    }
    map.push_str("- [Session notes](notes.md): Hand-written notes from any harness. Read at closeout when generated journals are insufficient.\n");
    let map_path = folder.join("README.md");
    write_atomic(&map_path, &map)?;
    files.push(map_path);
    files.push(notes);
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Event;

    #[test]
    fn journal_is_capped_private_and_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let shelf = dir.path().join("shelf");
        fs::create_dir_all(shelf.join("project")).unwrap();
        fs::write(shelf.join("project/README.md"), "---\naudience: private\n---\n").unwrap();
        let secrets = Secrets::for_test(&[]);
        for index in 0..30 {
            let store = ShiftStore::create(&data, Path::new("/tmp/project")).unwrap();
            let mut meta = store.meta().unwrap();
            meta.created = format!("2026-11-{:02}T12:00:00Z", index % 28 + 1);
            meta.title = format!("Build item {index}");
            fs::write(store.dir.join("meta.json"), serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
            store.append(&Event::Question { id: "q".into(), agent: "c-001".into(), ask: "Continue?".into(), default: "Yes".into() }).unwrap();
            let files = roll_shift(&store, &shelf, &secrets, "project").unwrap();
            assert!(!files.is_empty());
        }
        let map = fs::read_to_string(shelf.join("project/journal/README.md")).unwrap();
        assert!(map.contains("audience: private"));
        let first = map.clone();
        let latest = ShiftStore::list(&data).into_iter().next().unwrap();
        let store = ShiftStore::open(&data, &latest.id).unwrap();
        roll_shift(&store, &shelf, &secrets, "project").unwrap();
        assert_eq!(first, map);
    }
}
