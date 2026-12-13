//! The Bookshelf loader. Catalog, then one contents page, then one piece.
//! Only matched pieces ever load. Lexical search, no embeddings, so the same
//! query always gives the same ranking.
//! [shelf: sweaty-shop/manual/bookshelf] [shelf: kev/working-rules/token-efficient-agent-context]

use std::path::{Path, PathBuf};

/// Caps from `context-rules.md`.
const CATALOG_CHARS: usize = 12_000;
const MAP_CHARS: usize = 12_000;
const PIECE_CHARS: usize = 6_000;
const INJECT_CHARS: usize = 4_800;
const SCORED_CHARS: usize = 20_000;

const STOP: &[&str] = &["the", "a", "an", "of", "to", "in", "for", "and", "or", "is", "on", "with", "how", "what", "when", "why", "this", "that", "it", "by", "at", "as", "be", "are", "do", "use", "using"];

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Map,
    Piece,
}

#[derive(Clone, Debug)]
pub struct Piece {
    /// Path from the shelf root, such as `harness/providers/kimi-code.md`.
    pub path: String,
    pub name: String,
    pub description: String,
    /// `verified:` from the front matter, when the piece carries a date.
    pub verified: Option<String>,
    pub private: bool,
    /// False when the front matter says `inject: never`. A journal is found by
    /// search and read on demand. It never rides into a prompt on a word match.
    pub inject: bool,
    kind: Kind,
    body: String,
    body_lower: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub description: String,
    pub score: u32,
}

#[derive(Debug)]
pub struct Shelf {
    pub root: PathBuf,
    /// Private books load only while the boss has them open. The boss can
    /// flip it while agents are running, so it is shared, not copied.
    allow_private: std::sync::Arc<std::sync::atomic::AtomicBool>,
    catalog: String,
    pieces: Vec<Piece>,
}

impl Shelf {
    pub fn load(root: PathBuf, allow_private: bool) -> Shelf {
        Self::shared(root, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(allow_private)))
    }

    /// A shelf whose private books several holders can open and close at once.
    pub fn shared(root: PathBuf, allow_private: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Shelf {
        let catalog = std::fs::read_to_string(root.join("CATALOG.md")).unwrap_or_default();
        let mut files: Vec<PathBuf> = Vec::new();
        collect(&root, &root, &mut files);
        let mut private_dirs: Vec<String> = Vec::new();
        let mut pieces = Vec::new();
        for file in &files {
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            let path = rel(&root, file);
            let (meta, body) = frontmatter(&text);
            let private_here = meta.get("audience").is_some_and(|a| a.contains("private"));
            if file.file_name().is_some_and(|n| n == "README.md") && private_here {
                private_dirs.push(path.trim_end_matches("README.md").to_string());
            }
            let kind = if file.file_name().is_some_and(|n| n == "README.md" || n == "CATALOG.md") { Kind::Map } else { Kind::Piece };
            let scored: String = body.chars().take(SCORED_CHARS).collect();
            pieces.push(Piece {
                path,
                name: meta.get("name").cloned().unwrap_or_else(|| stem(file)),
                description: meta.get("description").cloned().unwrap_or_default(),
                verified: meta.get("verified").cloned(),
                private: private_here,
                inject: !meta.get("inject").is_some_and(|v| v.trim() == "never"),
                kind,
                body_lower: scored.to_lowercase(),
                body,
            });
        }
        for piece in &mut pieces {
            piece.private = private_dirs.iter().any(|dir| piece.path.starts_with(dir.as_str()));
        }
        Shelf { root, allow_private, catalog, pieces }
    }

    /// Open or close the private books. Takes effect on the next search or read.
    pub fn set_private(&self, open: bool) {
        self.allow_private.store(open, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn private_open(&self) -> bool {
        self.allow_private.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.catalog.is_empty()
    }

    /// The shelf. Cheap enough to inline.
    pub fn catalog(&self) -> String {
        cap(&self.catalog, CATALOG_CHARS)
    }

    /// One contents page. A folder with no map lists what it holds.
    pub fn open(&self, folder: &str) -> Result<String, String> {
        let folder = safe_rel(folder)?;
        if folder.is_empty() {
            return Ok(self.catalog());
        }
        let dir = self.root.join(&folder);
        if !dir.is_dir() {
            return Err(format!("{folder} is not a folder on the shelf. Start from shelf_catalog."));
        }
        let map = std::fs::read_to_string(dir.join("README.md")).unwrap_or_default();
        if !map.trim().is_empty() {
            return Ok(cap(&strip_frontmatter(&map), MAP_CHARS));
        }
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if e.path().is_dir() { format!("{name}/") } else { name }
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        Ok(cap(&names.join("\n"), MAP_CHARS))
    }

    /// One piece.
    pub fn read(&self, path: &str) -> Result<String, String> {
        let path = safe_rel(path)?;
        if path.is_empty() {
            return Err("shelf_read needs the path of a piece, such as harness/providers/kimi-code.md".into());
        }
        let Some(piece) = self.pieces.iter().find(|p| p.path == path) else {
            return Err(format!("{path} is not on the shelf. shelf_search or shelf_open to find the right path."));
        };
        if piece.private && !self.private_open() {
            return Err(format!("{path} is in a private book. The boss opens those himself."));
        }
        Ok(cap(&strip_frontmatter(&piece.body), PIECE_CHARS))
    }

    /// Ranked pieces for a query. Title and path count most, then the one
    /// liner, then the body. Private books stay out unless opened.
    pub fn search(&self, query: &str, max: usize) -> Vec<Hit> {
        let terms: Vec<regex::Regex> = terms(query)
            .iter()
            .filter_map(|t| regex::Regex::new(&format!(r"\b{}", regex::escape(t))).ok())
            .collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<Hit> = self
            .pieces
            .iter()
            .filter(|p| p.kind == Kind::Piece && (!p.private || self.private_open()))
            .filter_map(|p| {
                let title = format!("{} {}", p.name, p.path).to_lowercase();
                let description = p.description.to_lowercase();
                let mut score = 0u32;
                for term in &terms {
                    let word = term.as_str().trim_start_matches(r"\b");
                    if title.contains(word) {
                        score += 8;
                    }
                    if description.contains(word) {
                        score += 4;
                    }
                    score += term.find_iter(&p.body_lower).count().min(5) as u32;
                }
                (score > 0).then(|| Hit { path: p.path.clone(), name: p.name.clone(), description: p.description.clone(), score })
            })
            .collect();
        hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        hits.truncate(max);
        hits
    }

    /// The top pieces for a prompt, best first. What gets injected. A piece that
    /// said `inject: never` is skipped, and the search widens so it costs no slot.
    pub fn top(&self, query: &str, count: usize) -> Vec<(String, String)> {
        self.search(query, count * 4)
            .into_iter()
            .filter_map(|hit| self.pieces.iter().find(|p| p.path == hit.path))
            .filter(|p| p.inject)
            .take(count)
            .map(|p| (p.path.clone(), cap(&strip_frontmatter(&p.body), INJECT_CHARS)))
            .collect()
    }

    /// The `verified:` date a piece carries, when it carries one.
    pub fn verified(&self, path: &str) -> Option<&str> {
        self.pieces.iter().find(|p| p.path == path).and_then(|p| p.verified.as_deref())
    }

    pub fn piece_count(&self) -> usize {
        self.pieces.iter().filter(|p| p.kind == Kind::Piece).count()
    }

    pub fn map_count(&self) -> usize {
        self.pieces.iter().filter(|p| p.kind == Kind::Map).count()
    }
}

fn cap(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    let more = text.chars().count() - max;
    format!("{cut}\n\n[{more} more characters not shown]")
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with('.') && !name.starts_with('_') {
                collect(root, &path, out);
            }
        } else if name.ends_with(".md") && !name.starts_with('.') {
            out.push(path);
        }
    }
}

fn rel(root: &Path, file: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/")
}

fn stem(file: &Path) -> String {
    file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path under the shelf root. `..` and absolute paths are refused.
fn safe_rel(raw: &str) -> Result<String, String> {
    let raw = raw.trim().trim_start_matches("./").trim_end_matches('/');
    if raw == "." || raw.is_empty() {
        return Ok(String::new());
    }
    if raw.starts_with('/') || raw.contains('\\') || raw.split('/').any(|part| part == "..") || raw.contains(':') {
        return Err("that path is not on the shelf".into());
    }
    Ok(raw.to_string())
}

/// The YAML front matter of a piece. Only what the shelf needs is read.
/// A value may wrap onto indented lines, and `metadata:` holds nested keys.
fn frontmatter(text: &str) -> (std::collections::HashMap<String, String>, String) {
    let mut meta = std::collections::HashMap::new();
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return (meta, text.to_string());
    }
    let mut parent: Option<String> = None;
    let mut last_key: Option<String> = None;
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        match line.split_once(':') {
            // Nested under an empty key, such as `metadata:`.
            Some((key, value)) if line.starts_with(' ') && parent.is_some() => {
                meta.insert(key.trim().to_string(), value.trim().trim_matches('"').to_string());
                last_key = Some(key.trim().to_string());
            }
            // The wrapped tail of the value above it.
            Some(_) | None if line.starts_with(' ') => {
                if let Some(key) = &last_key {
                    let joined = format!("{} {}", meta.get(key).map(String::as_str).unwrap_or(""), line.trim());
                    meta.insert(key.clone(), joined.trim().to_string());
                }
            }
            // A key with nothing after it opens a nested block.
            Some((key, value)) if value.trim().is_empty() => {
                parent = Some(key.trim().to_string());
                last_key = None;
            }
            Some((key, value)) => {
                meta.insert(key.trim().to_string(), value.trim().trim_matches('"').to_string());
                last_key = Some(key.trim().to_string());
                parent = None;
            }
            // A line with no key and no indentation is not front matter worth keeping.
            _ => {}
        }
    }
    (meta, text.to_string())
}

/// The body with its front matter removed.
fn strip_frontmatter(text: &str) -> String {
    if !text.starts_with("---\n") {
        return text.to_string();
    }
    match text[4..].find("\n---") {
        Some(end) => text[4 + end + 4..].trim_start_matches('\n').to_string(),
        None => text.to_string(),
    }
}

fn terms(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|t| t.len() >= 2 && !STOP.contains(&t))
        .map(String::from)
        .collect()
}

/// The three lines every shelf tool ends with when the shelf is missing.
pub fn missing(root: &Path) -> String {
    format!("There is no bookshelf at {}. Point shop.toml [shop] bookshelf at one.", root.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf() -> (tempfile::TempDir, Shelf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("harness/providers")).unwrap();
        std::fs::create_dir_all(root.join("harness/loops")).unwrap();
        std::fs::write(root.join("harness/loops/stop-rules.md"), "---\nname: stop-rules\ndescription: When to stop a loop that stopped paying for itself\n---\n\nThree turns with no progress means stop.\n").unwrap();
        std::fs::create_dir_all(root.join("jobhunt/chapter")).unwrap();
        std::fs::write(root.join("CATALOG.md"), "# Shelf\n\n- [harness](harness/README.md): Use when building an agent harness.\n").unwrap();
        std::fs::write(
            root.join("harness/README.md"),
            "---\nbook: harness\n---\n\n# harness\n\n- [providers/](providers/): Use when pricing work.\n",
        )
        .unwrap();
        std::fs::write(root.join("harness/providers/README.md"), "# providers\n\n- [kimi-code](kimi-code.md): Use when calling Kimi.\n").unwrap();
        std::fs::write(
            root.join("harness/providers/kimi-code.md"),
            "---\nname: kimi-code\ndescription: Kimi Code endpoints, tier structure, how quota is\n  counted, the User-Agent rule\nmetadata:\n  type: reference\n  verified: 2026-12-11\n---\n\n# Kimi Code\n\nThe coding endpoint is api.kimi.ai.\n",
        )
        .unwrap();
        std::fs::write(root.join("jobhunt/README.md"), "---\nbook: jobhunt\naudience: private\n---\n\n# jobhunt\n").unwrap();
        std::fs::write(root.join("jobhunt/chapter/README.md"), "# chapter\n").unwrap();
        std::fs::write(root.join("jobhunt/chapter/offer.md"), "---\nname: offer\n---\n\nSalary numbers for the offer.\n").unwrap();
        let shelf = Shelf::load(root.clone(), false);
        (dir, shelf)
    }

    #[test]
    fn the_reading_path_goes_catalog_map_piece() {
        let (_dir, shelf) = shelf();
        assert!(shelf.catalog().contains("building an agent harness"));
        let map = shelf.open("harness").unwrap();
        assert!(map.contains("providers/"));
        let map = shelf.open("harness/providers").unwrap();
        assert!(map.contains("kimi-code"));
        let piece = shelf.read("harness/providers/kimi-code.md").unwrap();
        assert!(piece.starts_with("# Kimi Code"), "the front matter is not shown");
        assert!(!piece.contains("name: kimi-code"));
    }

    #[test]
    fn a_wrapped_description_is_joined() {
        let (_dir, shelf) = shelf();
        let hit = shelf.search("quota counted user agent", 5).remove(0);
        assert_eq!(hit.path, "harness/providers/kimi-code.md");
        assert_eq!(hit.description, "Kimi Code endpoints, tier structure, how quota is counted, the User-Agent rule");
    }

    #[test]
    fn private_books_stay_out_until_opened() {
        let (_dir, shelf) = shelf();
        assert!(shelf.search("salary offer numbers", 10).is_empty());
        assert!(shelf.read("jobhunt/chapter/offer.md").is_err());
        shelf.set_private(true);
        assert_eq!(shelf.search("salary offer numbers", 10)[0].path, "jobhunt/chapter/offer.md");
        assert!(shelf.read("jobhunt/chapter/offer.md").unwrap().contains("Salary numbers"));
    }

    #[test]
    fn a_piece_that_said_inject_never_is_found_and_read_and_never_injected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("sweaty-shop/journal")).unwrap();
        std::fs::create_dir_all(root.join("harness")).unwrap();
        std::fs::write(
            root.join("sweaty-shop/journal/2026-12.md"),
            "---\nname: journal-2026-12\ndescription: The shifts of December. Use when a task needs the history of the stop rules.\ninject: never\n---\n\n# Journal\n\nstop rules, stop rules, stop rules.\n",
        )
        .unwrap();
        std::fs::write(root.join("harness/loops.md"), "---\nname: loops\ndescription: Loop hygiene.\n---\n\nThree turns with no progress means stop.\n").unwrap();
        let shelf = Shelf::load(root, false);

        // The journal outranks the rule on a word match.
        assert_eq!(shelf.search("stop rules", 5)[0].path, "sweaty-shop/journal/2026-12.md");
        assert!(shelf.read("sweaty-shop/journal/2026-12.md").unwrap().starts_with("# Journal"), "and it is still read on demand");
        // And it never rides into a prompt, nor costs the rule its slot.
        let top = shelf.top("stop rules", 3);
        assert_eq!(top.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(), ["harness/loops.md"]);
    }

    #[test]
    fn a_folder_with_no_map_lists_itself_and_a_bad_path_is_refused() {
        let (_dir, shelf) = shelf();
        let list = shelf.open("harness/loops").unwrap();
        assert!(list.contains("stop-rules.md"), "a folder with no map lists what it holds");
        assert!(shelf.open("../../etc").is_err());
        assert!(shelf.read("/etc/passwd").is_err());
        assert!(shelf.read("nope.md").is_err());
        assert!(shelf.open("no-such-folder").is_err());
    }

    #[test]
    fn search_is_lexical_and_stable() {
        let (_dir, shelf) = shelf();
        let a = shelf.search("kimi endpoint", 5);
        let b = shelf.search("Kimi   endpoint!!", 5);
        assert_eq!(a, b, "the same words rank the same way");
        assert!(shelf.search("the of and", 5).is_empty(), "stop words are not a query");
        assert_eq!(shelf.piece_count(), 3);
        assert_eq!(shelf.map_count(), 5);
    }

    #[test]
    fn injected_pieces_are_capped() {
        let (_dir, shelf) = shelf();
        let top = shelf.top("kimi code endpoint quota", 3);
        assert_eq!(top[0].0, "harness/providers/kimi-code.md");
        assert_eq!(top.len(), 1);
        assert!(top[0].1.len() < INJECT_CHARS);
        assert!(!format!("{top:?}").contains("name: kimi-code"));
    }

    #[test]
    fn an_empty_root_is_an_empty_shelf() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = Shelf::load(dir.path().to_path_buf(), false);
        assert!(shelf.is_empty());
        assert!(shelf.search("anything", 3).is_empty());
    }
}
