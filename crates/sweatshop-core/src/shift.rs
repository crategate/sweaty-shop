//! The shift log. Append-only JSONL, replayed to restore state.
//!
//! Live-only events are never written. A corrupt line is skipped and logged,
//! it never takes a shift down. Checkpoints are content addressed, so a restore
//! is a file read and a duplicate costs nothing.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::event::Event;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Time plus a counter. Sortable, unique within a process, no dependency.
pub fn new_id(prefix: &str) -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{n:02x}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShiftMeta {
    pub id: String,
    pub cwd: String,
    pub created: String,
    pub title: String,
}

pub struct ShiftStore {
    pub id: String,
    pub dir: PathBuf,
    writer: Mutex<Option<File>>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 120
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl ShiftStore {
    pub fn dir_of(data_dir: &Path, id: &str) -> PathBuf {
        data_dir.join("shifts").join(id)
    }

    pub fn create(data_dir: &Path, cwd: &Path) -> Result<ShiftStore> {
        let id = new_id("shift");
        let dir = Self::dir_of(data_dir, &id);
        fs::create_dir_all(dir.join("checkpoints")).with_context(|| format!("creating {}", dir.display()))?;
        let meta = ShiftMeta {
            id: id.clone(),
            cwd: cwd.display().to_string(),
            created: now(),
            title: String::new(),
        };
        fs::write(dir.join("meta.json"), serde_json::to_vec_pretty(&meta)?)?;
        let file = OpenOptions::new().create(true).append(true).open(dir.join("events.jsonl"))?;
        Ok(ShiftStore { id, dir, writer: Mutex::new(Some(file)) })
    }

    pub fn open(data_dir: &Path, id: &str) -> Result<ShiftStore> {
        if !safe_id(id) {
            bail!("bad shift id");
        }
        let dir = Self::dir_of(data_dir, id);
        if !dir.join("events.jsonl").exists() {
            bail!("shift {id} does not exist");
        }
        fs::create_dir_all(dir.join("checkpoints"))?;
        let file = OpenOptions::new().create(true).append(true).open(dir.join("events.jsonl"))?;
        Ok(ShiftStore { id: id.to_string(), dir, writer: Mutex::new(Some(file)) })
    }

    /// Newest first.
    pub fn list(data_dir: &Path) -> Vec<ShiftMeta> {
        let Ok(entries) = fs::read_dir(data_dir.join("shifts")) else {
            return Vec::new();
        };
        let mut metas: Vec<ShiftMeta> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| fs::read(e.path().join("meta.json")).ok())
            .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
            .collect();
        metas.sort_by(|a, b| b.created.cmp(&a.created));
        metas
    }

    pub fn meta(&self) -> Option<ShiftMeta> {
        let bytes = fs::read(self.dir.join("meta.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn set_title(&self, title: &str) -> Result<()> {
        if let Some(mut meta) = self.meta() {
            meta.title = title.chars().take(80).collect();
            let bytes = serde_json::to_vec_pretty(&meta)?;
            let tmp = self.dir.join("meta.json.tmp");
            fs::write(&tmp, bytes)?;
            fs::rename(&tmp, self.dir.join("meta.json"))?;
        }
        Ok(())
    }

    /// Append one event. Live-only events are dropped here, by design.
    pub fn append(&self, event: &Event) -> Result<()> {
        if event.is_live_only() {
            return Ok(());
        }
        self.append_json(serde_json::to_value(event)?)?;
        Ok(())
    }

    /// Append a line that is already JSON, with its timestamp.
    pub fn append_json(&self, mut value: serde_json::Value) -> Result<()> {
        if let Some(obj) = value.as_object_mut() {
            obj.insert("ts".into(), serde_json::Value::String(now()));
        }
        let mut line = serde_json::to_vec(&value)?;
        line.push(b'\n');
        let mut guard = self.writer.lock().map_err(|_| anyhow::anyhow!("shift writer poisoned"))?;
        if let Some(file) = guard.as_mut() {
            file.write_all(&line).context("appending to the shift log")?;
            file.flush().ok();
        }
        Ok(())
    }

    /// Replay the log in order. Corrupt lines are skipped.
    pub fn load(&self) -> Vec<Event> {
        let Ok(file) = File::open(self.dir.join("events.jsonl")) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Event>(&line) {
                Ok(event) => out.push(event),
                Err(e) => tracing::warn!("skipping a corrupt shift line, {e}"),
            }
        }
        out
    }

    fn write_atomic(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let tmp = self.dir.join(format!("{name}.tmp"));
        fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, self.dir.join(name)).context("replacing a shift file")?;
        Ok(())
    }

    /// The composer draft. Written on every change, so a crash loses nothing.
    pub fn save_draft(&self, text: &str) -> Result<()> {
        self.write_atomic("draft.txt", text.as_bytes())
    }

    pub fn load_draft(&self) -> String {
        fs::read_to_string(self.dir.join("draft.txt")).unwrap_or_default()
    }

    pub fn save_json(&self, name: &str, value: &serde_json::Value) -> Result<()> {
        self.write_atomic(name, &serde_json::to_vec_pretty(value)?)
    }

    pub fn load_json(&self, name: &str) -> Option<serde_json::Value> {
        let bytes = fs::read(self.dir.join(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Store pre-change content. Returns its id.
    pub fn checkpoint(&self, content: &[u8]) -> Result<String> {
        let id = format!("{:x}", Sha256::digest(content));
        let path = self.dir.join("checkpoints").join(&id);
        if !path.exists() {
            fs::write(&path, content).with_context(|| format!("writing checkpoint {}", path.display()))?;
        }
        Ok(id)
    }

    /// True when the checkpoint exists, which is all a restore needs since the
    /// id is the hash of the content.
    pub fn restore(&self, id: &str) -> Result<Vec<u8>> {
        if !safe_id(id) {
            bail!("bad checkpoint id");
        }
        Ok(fs::read(self.dir.join("checkpoints").join(id))?)
    }

    /// The full text of a tool result, for reading after the history cut it.
    pub fn save_tool_output(&self, call_id: &str, content: &str) -> Result<()> {
        let name: String = call_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let dir = self.dir.join("tools");
        fs::create_dir_all(&dir).ok();
        fs::write(dir.join(format!("{}.txt", &name[..name.len().min(80)])), content)?;
        Ok(())
    }

    /// Put back the last `count` file changes, newest first.
    ///
    /// A change is only put back while the file is still exactly as the agent
    /// left it. A file the boss touched since is left alone and named.
    pub fn undo_last(&self, count: usize) -> Result<Vec<String>> {
        let mut restored = Vec::new();
        let mut skipped = Vec::new();
        let changes: Vec<(String, Option<String>, String)> = self
            .load()
            .iter()
            .filter_map(|e| match e {
                Event::FileChange { path, checkpoint, after: Some(after), .. } => Some((path.clone(), checkpoint.clone(), after.clone())),
                _ => None,
            })
            .collect();
        for (path, before, after) in changes.into_iter().rev().take(count) {
            let current = fs::read(&path).unwrap_or_default();
            let id = format!("{:x}", Sha256::digest(&current));
            if id != *after {
                skipped.push(format!("{path} changed since, left alone"));
                continue;
            }
            match before {
                // The file existed before. Put its old content back.
                Some(before) => {
                    let content = self.restore(&before)?;
                    if let Some(parent) = Path::new(&path).parent() {
                        fs::create_dir_all(parent).ok();
                    }
                    fs::write(&path, content)?;
                }
                // The agent created the file. Take it away again.
                None => fs::remove_file(&path)?,
            }
            restored.push(path);
        }
        self.append(&Event::Notice { text: format!("undo put back {} files", restored.len()) })?;
        restored.extend(skipped);
        Ok(restored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{AgentId, StopReason, Usage};

    #[test]
    fn append_then_replay_round_trips_and_skips_live_events() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp")).unwrap();
        store
            .append(&Event::User { id: "1".into(), agent: AgentId::from("chuma"), text: "hello".into(), shown: None })
            .unwrap();
        store.append(&Event::TextDelta { agent: AgentId::from("chuma"), text: "not persisted".into() }).unwrap();
        store
            .append(&Event::Assistant {
                id: "2".into(),
                agent: AgentId::from("chuma"),
                model: "glm-5.4".into(),
                reasoning: "thinking".into(),
                text: "hi".into(),
                tool_calls: vec![],
                usage: Usage::default(),
                stop: StopReason::Stop,
            })
            .unwrap();
        let events = ShiftStore::open(dir.path(), &store.id).unwrap().load();
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0], Event::User { .. }));
        assert!(matches!(events[1], Event::Assistant { .. }));
    }

    #[test]
    fn a_corrupt_line_does_not_take_the_shift_down() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp")).unwrap();
        store
            .append(&Event::Notice { text: "before".into() })
            .unwrap();
        {
            use std::io::Write;
            let mut f = OpenOptions::new().append(true).open(store.dir.join("events.jsonl")).unwrap();
            f.write_all(b"{not json\n").unwrap();
        }
        store.append(&Event::Notice { text: "after".into() }).unwrap();
        let events = store.load();
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn checkpoints_are_content_addressed_and_reversible() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp")).unwrap();
        let id = store.checkpoint(b"the old content").unwrap();
        assert_eq!(id.len(), 64);
        assert_eq!(store.restore(&id).unwrap(), b"the old content");
        assert!(store.restore("../../etc/passwd").is_err());
    }

    #[test]
    fn draft_survives_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp")).unwrap();
        store.save_draft("a giant prompt, half typed").unwrap();
        let reopened = ShiftStore::open(dir.path(), &store.id).unwrap();
        assert_eq!(reopened.load_draft(), "a giant prompt, half typed");
    }

    #[test]
    fn undo_puts_a_file_back_and_leaves_a_touched_one_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("a.txt");
        let other = root.join("b.txt");
        fs::write(&file, "version one").unwrap();
        fs::write(&other, "keep me").unwrap();
        let store = ShiftStore::create(&dir.path().join("data"), &root).unwrap();
        let agent = AgentId::from("c-001");
        let change = |path: &Path, old: &str, new: &str| Event::FileChange {
            agent: agent.clone(),
            call_id: "c".into(),
            path: path.display().to_string(),
            patch: String::new(),
            added: 1,
            removed: 1,
            checkpoint: Some(store.checkpoint(old.as_bytes()).unwrap()),
            after: Some(store.checkpoint(new.as_bytes()).unwrap()),
        };
        // a.txt goes one, two, three. b.txt goes keep me, changed.
        fs::write(&file, "version two").unwrap();
        store.append(&change(&file, "version one", "version two")).unwrap();
        fs::write(&file, "version three").unwrap();
        store.append(&change(&file, "version two", "version three")).unwrap();
        fs::write(&other, "changed").unwrap();
        store.append(&change(&other, "keep me", "changed")).unwrap();
        // The boss edits b.txt after the agent.
        fs::write(&other, "the boss was here").unwrap();

        let report = store.undo_last(3).unwrap();
        assert!(report[0].ends_with("a.txt"), "{report:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "version one", "both changes to a.txt go back");
        assert_eq!(fs::read_to_string(&other).unwrap(), "the boss was here", "a file the boss touched is never clobbered");
        let last = report.last().unwrap();
        assert!(last.contains("b.txt") && last.contains("left alone"), "{report:?}");
    }

    #[test]
    fn undo_removes_a_file_the_agent_created() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("new.txt");
        let store = ShiftStore::create(&dir.path().join("data"), &root).unwrap();
        fs::write(&file, "fresh").unwrap();
        store
            .append(&Event::FileChange {
                agent: AgentId::from("c-001"),
                call_id: "c".into(),
                path: file.display().to_string(),
                patch: String::new(),
                added: 1,
                removed: 0,
                checkpoint: None,
                after: Some(store.checkpoint(b"fresh").unwrap()),
            })
            .unwrap();
        assert_eq!(store.undo_last(1).unwrap(), vec![file.display().to_string()]);
        assert!(!file.exists());
    }

    #[test]
    fn an_older_log_without_the_after_field_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), Path::new("/tmp")).unwrap();
        store
            .append_json(serde_json::json!({"t": "file_change", "agent": "c-001", "call_id": "x", "path": "/tmp/a", "patch": "", "added": 1, "removed": 0}))
            .unwrap();
        let events = store.load();
        assert!(matches!(&events[0], Event::FileChange { after: None, checkpoint: None, .. }));
    }
}
