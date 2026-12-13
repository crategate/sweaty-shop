//! Web tools. Everything a page or a search gives back is scrubbed and capped
//! before the model sees it. [shelf: sweaty-shop/manual/web-tools]

use std::sync::Arc;

use serde_json::{json, Value};

use super::{cap_end, tool, Tool, ToolCtx, ToolOutput, READ_BYTES};

/// Keys never ride in on a page. Key shapes neither.
fn clean(ctx: &ToolCtx, text: &str) -> String {
    crate::scrub::scrub(&ctx.shop.secrets.redact(text)).clean
}

pub struct WebFetch;

impl WebFetch {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let Some(url) = args["url"].as_str().filter(|u| !u.trim().is_empty()) else {
            return ToolOutput::error("web_fetch needs a url");
        };
        match ctx.shop.web.fetch(url).await {
            Ok(page) => {
                let note = if page.stale {
                    "stale copy"
                } else if page.cached {
                    "from cache"
                } else {
                    "fetched"
                };
                let head = format!("{}  [{}]  ({})\n\n", page.final_url, page.status, note);
                let text = cap_end(&format!("{head}{}", clean(ctx, &page.text)), READ_BYTES, "page");
                ToolOutput::ok(text, format!("fetch {}  {} {}", host(&page.final_url), page.status, note))
            }
            Err(e) => ToolOutput::error(e),
        }
    }
}

tool!(
    WebFetch,
    "web_fetch",
    "Fetch a page as markdown. 20 second deadline. Fails fast with a reason.",
    json!({
        "type": "object",
        "properties": {"url": {"type": "string", "description": "The http or https address."}},
        "required": ["url"]
    })
);

fn host(url: &str) -> &str {
    url.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or(url)
}

pub struct WebSearch;

impl WebSearch {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let Some(query) = args["query"].as_str().filter(|q| !q.trim().is_empty()) else {
            return ToolOutput::error("web_search needs a query");
        };
        let max = (args["max_results"].as_u64().unwrap_or(6) as usize).clamp(1, 20);
        match ctx.shop.web.search(query, max).await {
            Ok(hits) if hits.is_empty() => ToolOutput::ok("Nothing found. Try other words.", format!("search {query:?}, 0 hits")),
            Ok(hits) => {
                let backend = hits[0].backend;
                let lines: Vec<String> = hits
                    .iter()
                    .map(|h| format!("{}\n  {}\n  {}", clean(ctx, &h.title), h.url, clean(ctx, &h.snippet)))
                    .collect();
                let text = format!("{}\n\nRead one in full with web_fetch.", cap_end(&lines.join("\n"), READ_BYTES, "results"));
                ToolOutput::ok(text, format!("search {query:?}, {} hits, {backend}", hits.len()))
            }
            Err(e) => ToolOutput::error(e),
        }
    }
}

tool!(
    WebSearch,
    "web_search",
    "Web search. Brave when a key is set, then DuckDuckGo. Each has its own deadline.",
    json!({
        "type": "object",
        "properties": {
            "query": {"type": "string", "description": "Search words."},
            "max_results": {"type": "integer", "description": "Default 6, maximum 20."}
        },
        "required": ["query"]
    })
);

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(WebSearch), Arc::new(WebFetch)]
}
