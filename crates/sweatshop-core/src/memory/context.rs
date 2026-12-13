//! Named, bounded context for independent units and their review stages.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bookshelf::Shelf;
use crate::prompt;
use crate::shift::ShiftStore;
use crate::workorder::Unit;

const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_ITEMS: usize = 100;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CheckResult {
    pub command: String,
    pub passed: bool,
    pub output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UnitResult {
    pub version: u32,
    pub unit: String,
    pub outcome: String,
    pub checks: Vec<CheckResult>,
    pub changed_files: Vec<String>,
    pub artifacts: Vec<String>,
    pub handoff: String,
}

#[derive(Clone, Debug, Default)]
pub struct Materialized {
    pub prompt: String,
    pub pieces: Vec<(String, String)>,
    pub tokens: usize,
}

fn relative(value: &str) -> bool {
    !value.is_empty() && Path::new(value).components().all(|part| matches!(part, Component::Normal(_)))
}

fn file_text(root: &Path, name: &str) -> Result<String, String> {
    if !relative(name) {
        return Err(format!("unsafe context path {name:?}"));
    }
    let path = root.join(name);
    let metadata = fs::metadata(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(format!("{} exceeds the {MAX_FILE_BYTES} byte context-file cap", path.display()));
    }
    fs::read_to_string(&path).map_err(|error| format!("cannot read {} as UTF-8: {error}", path.display()))
}

fn manifest_path(store: &ShiftStore, unit: &str) -> PathBuf {
    store.dir.join("units").join(format!("{unit}.json"))
}

pub fn write_result(store: &ShiftStore, result: &UnitResult) -> Result<PathBuf, String> {
    if !relative(&result.unit) {
        return Err(format!("unsafe unit id {:?}", result.unit));
    }
    let path = manifest_path(store, &result.unit);
    let text = format!("{}\n", serde_json::to_string_pretty(result).map_err(|error| error.to_string())?);
    super::write_atomic(&path, &text).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(path)
}

pub fn materialize(shelf: &Shelf, skills_root: &Path, store: &ShiftStore, unit: &Unit, worktree: &Path) -> Result<Materialized, String> {
    if unit.context.is_empty() {
        return Ok(Materialized::default());
    }
    let mut result = Materialized::default();
    let mut sections = Vec::new();
    for path in &unit.context.pieces {
        let body = shelf.read(path)?;
        result.pieces.push((path.clone(), body));
    }
    for name in &unit.context.skills {
        let path = format!("{name}/SKILL.md");
        let body = file_text(skills_root, &path)?;
        sections.push((format!("Skill: {name}"), body));
    }
    for path in &unit.context.files {
        sections.push((format!("Reference file: {path}"), file_text(worktree, path)?));
    }
    for dependency in &unit.context.dependencies {
        if !unit.depends_on.contains(dependency) {
            return Err(format!("unit {} names context dependency {dependency}, which is not in depends_on", unit.id));
        }
        if !relative(dependency) {
            return Err(format!("unsafe dependency id {dependency:?}"));
        }
        let body = file_text(&store.dir.join("units"), &format!("{dependency}.json"))?;
        sections.push((format!("Dependency result: {dependency}"), body));
    }
    for (title, body) in sections {
        result.prompt.push_str(&format!("\n\n## {title}\n\n{body}"));
        result.tokens = prompt::tokens(&result.prompt) + result.pieces.iter().map(|(path, body)| prompt::tokens(path) + prompt::tokens(body)).sum::<usize>();
        if result.tokens > unit.context.max_tokens {
            return Err(format!("unit {} context needs {} tokens, above its {} token ceiling", unit.id, result.tokens, unit.context.max_tokens));
        }
    }
    result.tokens = prompt::tokens(&result.prompt) + result.pieces.iter().map(|(path, body)| prompt::tokens(path) + prompt::tokens(body)).sum::<usize>();
    if result.tokens > unit.context.max_tokens {
        return Err(format!("unit {} context needs {} tokens, above its {} token ceiling", unit.id, result.tokens, unit.context.max_tokens));
    }
    Ok(result)
}

pub fn bounded_strings(items: &[String]) -> Vec<String> {
    items.iter().take(MAX_ITEMS).map(|item| item.chars().take(500).collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workorder::{Check, Size, UnitContext};

    fn unit() -> Unit {
        Unit {
            id: "child".into(),
            title: "Child".into(),
            outcome: "Uses the parent".into(),
            check: Check::Command { argv: vec!["true".into()], cwd: ".".into() },
            files: vec![],
            depends_on: vec!["parent".into()],
            kind: "code".into(),
            size: Size::S,
            persona: 0.0,
            lead: "lead".into(),
            polish: false,
            sensitive: false,
            context: UnitContext::default(),
        }
    }

    #[test]
    fn named_context_loads_and_overflow_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let shelf_root = dir.path().join("shelf");
        fs::create_dir_all(shelf_root.join("project")).unwrap();
        fs::write(shelf_root.join("CATALOG.md"), "# Catalog\n").unwrap();
        fs::write(shelf_root.join("project/rule.md"), "---\nname: rule\n---\nUse the named rule.\n").unwrap();
        let worktree = dir.path().join("worktree");
        fs::create_dir_all(&worktree).unwrap();
        fs::write(worktree.join("reference.txt"), "Only this file.\n").unwrap();
        let skills = dir.path().join("skills");
        fs::create_dir_all(skills.join("test-skill")).unwrap();
        fs::write(skills.join("test-skill/SKILL.md"), "Use this skill.\n").unwrap();
        let store = ShiftStore::create(&dir.path().join("data"), &worktree).unwrap();
        write_result(&store, &UnitResult {
            version: 1,
            unit: "parent".into(),
            outcome: "Parent works".into(),
            checks: vec![CheckResult { command: "true".into(), passed: true, output: String::new() }],
            changed_files: vec!["parent.rs".into()],
            artifacts: vec![],
            handoff: "Call parent().".into(),
        }).unwrap();
        let mut unit = unit();
        unit.context.pieces = vec!["project/rule.md".into()];
        unit.context.skills = vec!["test-skill".into()];
        unit.context.files = vec!["reference.txt".into()];
        unit.context.dependencies = vec!["parent".into()];
        let got = materialize(&Shelf::load(shelf_root, false), &skills, &store, &unit, &worktree).unwrap();
        assert!(got.prompt.contains("Call parent()"));
        assert!(got.prompt.contains("Only this file"));
        assert_eq!(got.pieces.len(), 1);
        unit.context.max_tokens = 2;
        assert!(materialize(&Shelf::load(dir.path().join("shelf"), false), &skills, &store, &unit, &worktree).is_err());
    }

    #[test]
    fn empty_context_loads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = ShiftStore::create(dir.path(), dir.path()).unwrap();
        let got = materialize(&Shelf::load(dir.path().join("shelf"), false), dir.path(), &store, &unit(), dir.path()).unwrap();
        assert!(got.prompt.is_empty());
        assert!(got.pieces.is_empty());
    }
}
