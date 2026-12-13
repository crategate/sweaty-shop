//! Fetch and search that never hang. A hard deadline on every call, retries
//! inside it, a disk cache, and a fallback chain for search.
//! [shelf: sweaty-shop/manual/web-tools] [shelf: kev/machine-and-tools/web-search-fallbacks]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::StreamExt;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::config::WebSection;
use crate::secrets::{Secret, Secrets};

const MAX_BODY: usize = 5_000_000;
const MAX_TEXT: usize = 60_000;
const CACHE_TTL_SECS: u64 = 3_600;
const PACE: Duration = Duration::from_millis(750);
const ATTEMPTS: usize = 3;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub url: String,
    pub final_url: String,
    pub status: u16,
    pub text: String,
    #[serde(default)]
    pub cached: bool,
    #[serde(default)]
    pub stale: bool,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub backend: &'static str,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    at: u64,
    page: Page,
}

pub struct Web {
    /// Direct first, then one per proxy. Requests rotate across all of them.
    clients: Vec<reqwest::Client>,
    next: AtomicUsize,
    cache_dir: PathBuf,
    timeout: Duration,
    brave: Option<Secret>,
    brave_env: String,
    pace: Mutex<HashMap<String, Instant>>,
}

impl Web {
    pub fn new(cfg: &WebSection, secrets: &Secrets, cache_dir: PathBuf) -> anyhow::Result<Web> {
        let timeout = Duration::from_secs(cfg.timeout_secs.max(1));
        let build = |proxy: Option<&str>| -> anyhow::Result<reqwest::Client> {
            let mut builder = reqwest::Client::builder().user_agent(&cfg.user_agent).timeout(timeout);
            if let Some(proxy) = proxy {
                builder = builder.proxy(reqwest::Proxy::all(proxy)?);
            }
            Ok(builder.build()?)
        };
        let mut clients = vec![build(None)?];
        for proxy in &cfg.proxies {
            match build(Some(proxy)) {
                Ok(client) => clients.push(client),
                Err(e) => tracing::warn!("skipping proxy {proxy}. {e}"),
            }
        }
        std::fs::create_dir_all(&cache_dir).ok();
        Ok(Web {
            clients,
            next: AtomicUsize::new(0),
            cache_dir,
            timeout,
            brave: secrets.get(&cfg.brave_key_env),
            brave_env: cfg.brave_key_env.clone(),
            pace: Mutex::new(HashMap::new()),
        })
    }

    pub fn has_brave(&self) -> bool {
        self.brave.is_some()
    }

    fn client(&self) -> &reqwest::Client {
        &self.clients[self.next.fetch_add(1, Ordering::Relaxed) % self.clients.len()]
    }

    /// Never hit one domain twice inside the pacing window.
    async fn pace(&self, host: &str) {
        let wait = {
            let Ok(mut map) = self.pace.lock() else { return };
            let now = Instant::now();
            let until = map.entry(host.to_string()).or_insert(now).clone() + PACE;
            map.insert(host.to_string(), now.max(until));
            until.saturating_duration_since(now)
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait.min(PACE)).await;
        }
    }

    /// A page as markdown. A hung or failed fetch returns fast with the reason,
    /// or a stale copy from the cache when there is one.
    pub async fn fetch(&self, raw: &str) -> Result<Page, String> {
        let url = check_url(raw)?;
        let url = url.to_string();
        if let Some(page) = self.cache_get(&url, true) {
            return Ok(page);
        }
        let host = Url::parse(&url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let deadline = Instant::now() + self.timeout;
        let mut why = String::from("no attempt made");
        for attempt in 0..ATTEMPTS {
            self.pace(&host).await;
            if Instant::now() >= deadline {
                why = "the deadline passed".into();
                break;
            }
            match tokio::time::timeout_at(deadline.into(), self.once(&url)).await {
                Ok(Ok(page)) => {
                    self.cache_put(&url, &page);
                    return Ok(page);
                }
                // 429 and 5xx are worth another try, inside the deadline.
                Ok(Err((status, _))) if matches!(status, 429 | 500..=599) && attempt + 1 < ATTEMPTS => {
                    why = format!("http {status}");
                    let jitter = u64::from(attempt as u8) * 37;
                    tokio::time::sleep(Duration::from_millis(400 << attempt) + Duration::from_millis(jitter)).await;
                }
                Ok(Err((status, text))) => {
                    why = if text.is_empty() { format!("http {status}") } else { format!("http {status}. {}", text.chars().take(200).collect::<String>()) };
                    break;
                }
                Err(_) => {
                    why = format!("no answer inside {} seconds", self.timeout.as_secs());
                    break;
                }
            }
        }
        if let Some(mut page) = self.cache_get(&url, false) {
            page.stale = true;
            page.text = format!("The fetch failed, {why}. This is an older copy.\n\n{}", page.text);
            return Ok(page);
        }
        Err(format!("could not fetch {url}. {why}"))
    }

    async fn once(&self, url: &str) -> Result<Page, (u16, String)> {
        let resp = self.client().get(url).send().await.map_err(|e| (0u16, e.to_string()))?;
        let status = resp.status().as_u16();
        let final_url = resp.url().to_string();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut stream = resp.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| (status, e.to_string()))?;
            let room = MAX_BODY.saturating_sub(body.len());
            body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if body.len() >= MAX_BODY {
                break;
            }
        }
        if status == 0 || status >= 400 {
            return Err((status, String::from_utf8_lossy(&body[..body.len().min(2_000)]).into_owned()));
        }
        let text = if body.contains(&0) {
            format!("[binary, {} bytes, {content_type}]", body.len())
        } else if content_type.contains("html") {
            let html = String::from_utf8_lossy(&body);
            let markdown = htmd::HtmlToMarkdown::builder()
                .skip_tags(vec!["script", "style", "noscript", "svg", "head", "nav", "footer"])
                .build()
                .convert(html.as_ref())
                .map_err(|e| (status, format!("could not read the html. {e}")))?;
            // The title lives in the head, which is skipped. A page is easier to place with it.
            match title(&html) {
                Some(title) if !title.is_empty() && !markdown.starts_with(&format!("# {title}")) => {
                    format!("# {title}\n\n{markdown}")
                }
                _ => markdown,
            }
        } else {
            String::from_utf8_lossy(&body).into_owned()
        };
        let mut text = squeeze(&text);
        if text.chars().count() > MAX_TEXT {
            text = text.chars().take(MAX_TEXT).collect();
        }
        Ok(Page { url: url.to_string(), final_url, status, text, cached: false, stale: false })
    }

    /// Search. Brave first, then DuckDuckGo. Each gets its own deadline and a
    /// failure moves on instead of waiting.
    pub async fn search(&self, query: &str, count: usize) -> Result<Vec<Hit>, String> {
        let count = count.clamp(1, 20);
        let per = self.timeout / 2;
        let mut why = Vec::new();
        match tokio::time::timeout(per, self.brave(query, count)).await {
            Ok(Ok(hits)) if !hits.is_empty() => return Ok(hits),
            Ok(Ok(_)) => why.push("brave returned nothing".to_string()),
            Ok(Err(e)) => why.push(e),
            Err(_) => why.push("brave timed out".to_string()),
        }
        match tokio::time::timeout(per, self.duckduckgo(query, count)).await {
            Ok(Ok(hits)) if !hits.is_empty() => return Ok(hits),
            Ok(Ok(_)) => why.push("duckduckgo returned nothing".to_string()),
            Ok(Err(e)) => why.push(e),
            Err(_) => why.push("duckduckgo timed out".to_string()),
        }
        Err(format!("every search backend failed. {}", why.join(", ")))
    }

    async fn brave(&self, query: &str, count: usize) -> Result<Vec<Hit>, String> {
        let Some(key) = &self.brave else {
            return Err(format!("brave has no key. Set {} in ~/.config/llm/api-keys.env", self.brave_env));
        };
        self.pace("api.search.brave.com").await;
        let url = Url::parse_with_params("https://api.search.brave.com/res/v1/web/search", &[("q", query), ("count", &count.to_string())])
            .map_err(|e| e.to_string())?;
        let resp = self
            .client()
            .get(url)
            .header("X-Subscription-Token", key.expose())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| format!("brave. {e}"))?;
        let status = resp.status().as_u16();
        let body: serde_json::Value = resp.json().await.map_err(|e| format!("brave. {e}"))?;
        if status >= 400 {
            return Err(format!("brave http {status}"));
        }
        let results = body["web"]["results"].as_array().cloned().unwrap_or_default();
        Ok(results
            .iter()
            .filter_map(|r| {
                Some(Hit {
                    title: plain(r["title"].as_str()?),
                    url: r["url"].as_str()?.to_string(),
                    snippet: plain(r["description"].as_str().unwrap_or("")),
                    backend: "brave",
                })
            })
            .collect())
    }

    async fn duckduckgo(&self, query: &str, count: usize) -> Result<Vec<Hit>, String> {
        self.pace("html.duckduckgo.com").await;
        let url = Url::parse_with_params("https://html.duckduckgo.com/html/", &[("q", query)]).map_err(|e| e.to_string())?;
        let resp = self.client().get(url).send().await.map_err(|e| format!("duckduckgo. {e}"))?;
        let status = resp.status().as_u16();
        let html = resp.text().await.map_err(|e| format!("duckduckgo. {e}"))?;
        if status >= 400 {
            return Err(format!("duckduckgo http {status}"));
        }
        Ok(parse_duckduckgo(&html).into_iter().take(count).collect())
    }

    fn cache_path(&self, url: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        self.cache_dir.join(format!("fetch-{:x}.json", Sha256::digest(url.as_bytes())))
    }

    fn cache_get(&self, url: &str, fresh_only: bool) -> Option<Page> {
        let entry: CacheEntry = serde_json::from_slice(&std::fs::read(self.cache_path(url)).ok()?).ok()?;
        let age = now_secs().saturating_sub(entry.at);
        if fresh_only && (age > CACHE_TTL_SECS || entry.page.stale) {
            return None;
        }
        let mut page = entry.page;
        page.cached = true;
        page.stale = false;
        Some(page)
    }

    fn cache_put(&self, url: &str, page: &Page) {
        let entry = CacheEntry { at: now_secs(), page: page.clone() };
        if let Ok(bytes) = serde_json::to_vec(&entry) {
            let _ = std::fs::write(self.cache_path(url), bytes);
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Only http and https. Cloud metadata and link-local addresses are never a page.
fn check_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|_| format!("{raw} is not a URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{} is not allowed. Only http and https.", url.scheme()));
    }
    if url.host_str().is_none() {
        return Err(format!("{raw} has no host"));
    }
    let host = url.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let off_limits = match ip {
            std::net::IpAddr::V4(v4) => v4.is_link_local(),
            std::net::IpAddr::V6(v6) => v6.is_unicast_link_local() || v6.is_unique_local(),
        };
        if off_limits || host == "metadata.google.internal" {
            return Err("that address is a machine's own metadata, not a web page".into());
        }
    }
    Ok(url)
}

/// Blank lines collapse. A page should not spend its cap on whitespace.
fn squeeze(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blanks = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            blanks += 1;
            if blanks > 1 {
                continue;
            }
        } else {
            blanks = 0;
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Tags out, entities decoded, whitespace folded.
fn plain(html: &str) -> String {
    let text = html_escape::decode_html_entities(html);
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text of the first `<title>` tag, entities decoded.
fn title(html: &str) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap());
    re.captures(html).map(|c| plain(&c[1]))
}

fn ddg_links() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r#"(?s)<a[^>]*class="[^"]*result__a[^"]*"[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap())
}

fn ddg_snippets() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r#"(?s)<(?:a|div|td)[^>]*class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</(?:a|div|td)>"#).unwrap())
}

/// The HTML endpoint wraps every result in a redirect. The real URL is its `uddg`.
fn parse_duckduckgo(html: &str) -> Vec<Hit> {
    let snippets = ddg_snippets().captures_iter(html).map(|c| plain(&c[1])).collect::<Vec<_>>();
    ddg_links()
        .captures_iter(html)
        .enumerate()
        .filter_map(|(i, c)| {
            let href = html_escape::decode_html_entities(&c[1]).into_owned();
            let url = real_url(&href)?;
            Some(Hit { title: plain(&c[2]), url, snippet: snippets.get(i).cloned().unwrap_or_default(), backend: "duckduckgo" })
        })
        .collect()
}

fn real_url(href: &str) -> Option<String> {
    let full = if href.starts_with("//") { format!("https:{href}") } else { href.to_string() };
    let url = Url::parse(&full).ok()?;
    if url.host_str().is_some_and(|h| h.ends_with("duckduckgo.com")) {
        let target = url.query_pairs().find(|(k, _)| k == "uddg").map(|(_, v)| v.into_owned())?;
        return Url::parse(&target).ok().map(|u| u.to_string());
    }
    Some(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_and_never_metadata_addresses() {
        assert!(check_url("https://example.com/a?b=1").is_ok());
        assert!(check_url("http://127.0.0.1:3000/").is_ok(), "local development pages are fine");
        assert!(check_url("file:///etc/passwd").is_err());
        assert!(check_url("ftp://example.com").is_err());
        assert!(check_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(check_url("http://[fe80::1]/").is_err());
        assert!(check_url("not a url").is_err());
    }

    #[test]
    fn duckduckgo_results_are_read_out_of_the_html() {
        let html = r#"<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Ftoml%2Flatest%2Ftoml%2F&amp;rut=abc">toml - <b>Docs.rs</b></a>
<a class="result__snippet" href="x">Parse and <i>serialize</i> TOML. Fast.</a>
<a class="result__a" href="https://direct.example/page">Direct one</a>
<div class="result__snippet">Second snippet</div>"#;
        let hits = parse_duckduckgo(html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://docs.rs/toml/latest/toml/");
        assert_eq!(hits[0].title, "toml - Docs.rs");
        assert_eq!(hits[0].snippet, "Parse and serialize TOML. Fast.");
        assert_eq!(hits[1].url, "https://direct.example/page");
        assert_eq!(hits[1].snippet, "Second snippet");
        assert_eq!(backend_names(&hits), vec!["duckduckgo", "duckduckgo"]);
    }

    fn backend_names(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|h| h.backend).collect()
    }

    #[test]
    fn a_page_title_is_read_from_the_head() {
        assert_eq!(title("<html><head><TITLE>Toml &amp; friends</TITLE></head><body></body></html>").as_deref(), Some("Toml & friends"));
        assert_eq!(title("<html><body>no title</body></html>"), None);
    }

    #[test]
    fn whitespace_is_squeezed_and_entities_are_plain() {
        assert_eq!(squeeze("a\n\n\n\nb\n"), "a\n\nb\n");
        assert_eq!(plain("Parse and <i>serialize</i> &amp; serve"), "Parse and serialize & serve");
    }

    #[test]
    fn a_cached_page_is_served_twice_and_not_after_the_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = WebSection { timeout_secs: 5, user_agent: "x".into(), proxies: vec![], brave_key_env: "NO_SUCH_KEY".into() };
        let w = Web::new(&cfg, &Secrets::default(), dir.path().to_path_buf()).unwrap();
        let url = "https://example.com/cache-me";
        let page = Page { url: url.into(), final_url: url.into(), status: 200, text: "hello".into(), cached: false, stale: false };
        w.cache_put(url, &page);
        let got = w.cache_get(url, true).unwrap();
        assert!(got.cached && !got.stale && got.text == "hello");
        std::fs::write(w.cache_path(url), serde_json::to_vec(&CacheEntry { at: now_secs() - CACHE_TTL_SECS - 10, page: page.clone() }).unwrap()).unwrap();
        assert!(w.cache_get(url, true).is_none(), "past the TTL a fresh fetch is required");
        assert!(w.cache_get(url, false).is_some(), "and a stale copy still beats nothing");
    }
}
