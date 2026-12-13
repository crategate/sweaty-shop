//! Bookshelf tools. Catalog, open, search, read. The reading path in four tools.
//! [shelf: sweaty-shop/manual/bookshelf]

use std::sync::Arc;

use serde_json::{json, Value};

use super::{cap_end, tool, Tool, ToolCtx, ToolOutput};
use crate::bookshelf::Shelf;

fn shelf(ctx: &ToolCtx) -> &Shelf {
    &ctx.shop.shelf
}

pub struct ShelfCatalog;

impl ShelfCatalog {
    async fn run(&self, ctx: &ToolCtx, _args: Value) -> ToolOutput {
        if shelf(ctx).is_empty() {
            return ToolOutput::error(crate::bookshelf::missing(&shelf(ctx).root));
        }
        let catalog = shelf(ctx).catalog();
        ToolOutput::ok(catalog, format!("shelf catalog, {} pieces on the shelf", shelf(ctx).piece_count()))
    }
}

tool!(
    ShelfCatalog,
    "shelf_catalog",
    "The bookshelf catalog. One line per book and when to open it. Start here.",
    json!({"type": "object", "properties": {}})
);

pub struct ShelfOpen;

impl ShelfOpen {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        if shelf(ctx).is_empty() {
            return ToolOutput::error(crate::bookshelf::missing(&shelf(ctx).root));
        }
        let folder = args["path"].as_str().unwrap_or("");
        match shelf(ctx).open(folder) {
            Ok(map) => ToolOutput::ok(format!("{map}\n\nOpen a piece with shelf_read, or a chapter with shelf_open."), format!("shelf open {folder}")),
            Err(e) => ToolOutput::error(e),
        }
    }
}

tool!(
    ShelfOpen,
    "shelf_open",
    "One contents page of the bookshelf, by folder path. An empty path is the catalog.",
    json!({
        "type": "object",
        "properties": {"path": {"type": "string", "description": "Folder such as harness or harness/providers."}}
    })
);

pub struct ShelfSearch;

impl ShelfSearch {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        if shelf(ctx).is_empty() {
            return ToolOutput::error(crate::bookshelf::missing(&shelf(ctx).root));
        }
        let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) else {
            return ToolOutput::error("shelf_search needs a query");
        };
        let max = (args["max_results"].as_u64().unwrap_or(8) as usize).clamp(1, 20);
        let hits = shelf(ctx).search(query, max);
        if hits.is_empty() {
            return ToolOutput::ok("No piece matched. Try other words, or shelf_catalog to browse.", format!("shelf search {query:?}, 0 hits"));
        }
        let lines: Vec<String> = hits
            .iter()
            .map(|h| {
                let date = shelf(ctx)
                    .verified(&h.path)
                    .map(|d| format!("  verified {d}"))
                    .unwrap_or_default();
                format!("{}{date}\n  {}", h.path, h.description)
            })
            .collect();
        let mut out = lines.join("\n");
        out.push_str("\n\nRead one with shelf_read.");
        ToolOutput::ok(cap_end(&out, crate::tools::READ_BYTES, "results"), format!("shelf search {query:?}, {} hits", hits.len()))
    }
}

tool!(
    ShelfSearch,
    "shelf_search",
    "Search the bookshelf. Returns ranked pieces with their one line descriptions.",
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "Words to look for. Plain words rank best."},
            "max_results": {"type": "integer", "description": "Default 8, maximum 20."}
        },
        "required": ["query"]
    })
);

pub struct ShelfRead;

impl ShelfRead {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        if shelf(ctx).is_empty() {
            return ToolOutput::error(crate::bookshelf::missing(&shelf(ctx).root));
        }
        let path = args["path"].as_str().unwrap_or("");
        match shelf(ctx).read(path) {
            Ok(text) => ToolOutput::ok(text, format!("shelf read {path}")),
            Err(e) => ToolOutput::error(e),
        }
    }
}

tool!(
    ShelfRead,
    "shelf_read",
    "Read one bookshelf piece by its path.",
    json!({
        "type": "object",
        "properties": {"path": {"type": "string", "description": "Such as harness/providers/kimi-code.md."}},
        "required": ["path"]
    })
);

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(ShelfCatalog), Arc::new(ShelfSearch), Arc::new(ShelfOpen), Arc::new(ShelfRead)]
}
