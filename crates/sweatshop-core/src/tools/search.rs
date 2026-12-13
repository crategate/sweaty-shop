//! Regex search across the project. Lexical, no embeddings. Respects gitignore.
//! [shelf: sweaty-shop/manual/determinism]

use serde_json::{json, Value};

use super::{or_return, rel, resolve, tool, ToolCtx, ToolOutput, SEARCH_HITS};

pub struct Search;

impl Search {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let Some(pattern) = args["pattern"].as_str().filter(|p| !p.is_empty()) else {
            return ToolOutput::error("search needs a pattern");
        };
        let re = match regex::RegexBuilder::new(pattern).case_insensitive(args["ignore_case"].as_bool().unwrap_or(false)).build() {
            Ok(re) => re,
            Err(e) => return ToolOutput::error(format!("bad pattern. {e}")),
        };
        let raw = args["path"].as_str().unwrap_or(".");
        let root = or_return!(resolve(ctx, raw, false).await);
        if !root.is_dir() {
            return ToolOutput::error(format!("{raw} is not a directory."));
        }
        let max = (args["max_results"].as_u64().unwrap_or(SEARCH_HITS as u64) as usize).clamp(1, SEARCH_HITS);
        let glob = match args["glob"].as_str() {
            Some(g) if !g.is_empty() => match globset::GlobBuilder::new(g).literal_separator(true).build() {
                Ok(glob) => Some(glob.compile_matcher()),
                Err(e) => return ToolOutput::error(format!("bad glob. {e}")),
            },
            _ => None,
        };

        let mut hits = Vec::new();
        let mut hidden = 0usize;
        let walker = ignore::WalkBuilder::new(&root).hidden(false).filter_entry(|e| e.file_name() != ".git").build();
        'outer: for entry in walker.flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let path = entry.path();
            let name = rel(ctx, path);
            if glob.as_ref().is_some_and(|g| !g.is_match(&name)) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > 2_000_000 {
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else { continue };
            if bytes.iter().take(8_192).any(|&b| b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            for (i, line) in text.lines().enumerate() {
                if !re.is_match(line) {
                    continue;
                }
                if super::secret_in(&ctx.shop, line).is_some() {
                    hidden += 1;
                    continue;
                }
                let line = line.trim();
                let shown: String = line.chars().take(300).collect();
                hits.push(format!("{name}:{}: {shown}", i + 1));
                if hits.len() >= max {
                    break 'outer;
                }
            }
        }
        let mut out = if hits.is_empty() { String::from("No matches.") } else { hits.join("\n") };
        if hits.len() >= max {
            out.push_str(&format!("\n[{max} hits shown. Narrow the pattern or path for the rest.]"));
        }
        if hidden > 0 {
            out.push_str(&format!("\n[{hidden} matching lines hidden, they hold a credential]"));
        }
        ToolOutput::ok(out, format!("search {pattern:?} in {raw}, {} hits", hits.len()))
    }
}

tool!(
    Search,
    "search",
    "Regex search across files. Respects .gitignore. Up to 100 hits.",
    json!({
        "type": "object",
        "properties": {
            "pattern": {"type": "string", "description": "A regular expression."},
            "path": {"type": "string", "description": "Directory to search. Default the project root."},
            "glob": {"type": "string", "description": "Only files matching this glob, such as \"*.rs\"."},
            "ignore_case": {"type": "boolean", "description": "Default false."},
            "max_results": {"type": "integer", "description": "Default and maximum 100."}
        },
        "required": ["pattern"]
    })
);
