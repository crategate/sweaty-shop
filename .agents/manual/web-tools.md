---
name: web-tools
description: Fetch, search, proxies, and Brave control, none of which may hang. Use when a fetch or a search timed out, or when a task needs the boss's browser.
verified: 2026-12-12
---

# Web Tools

Search and browser access hanging is a repeated problem in the boss's last harness. Nothing here may hang. [shelf: kev/machine-and-tools/web-search-fallbacks]

## Fetch

Direct HTTP from Rust.

- Disk cache under `~/.cache/sweatshop/web/`, keyed by a hash of the URL.
- A hard deadline, 20 seconds by default. A hung call returns fast with a reason.
- Backoff with jitter on 429 and 5xx, two retries inside the deadline.
- Per-domain pacing.
- An optional proxy pool from `shop.toml`, rotated per request.
- An honest User-Agent that names the Shop.
- HTML to markdown before the model sees it.

## Search

Backends in order. Each has its own deadline. A failure moves to the next instead of waiting.

1. Brave Search API. Needs `BRAVE_SEARCH_API_KEY`.
2. DuckDuckGo HTML endpoint. The boss's verified fallback.
3. Z.ai search MCP, once an MCP client exists.

## Brave control

Never an embedded browser. The boss said so.

- Google's `chrome-devtools-mcp` drives any Chromium binary with `--executable-path`, or attaches to a running Brave with `--browser-url`.
- Newer Brave asks for remote debugging to be allowed once at `brave://inspect`.
- The Shop needs a small MCP client to use it. That client is the first job after the MVP. [shelf: harness/browser/brave-control]

## The boss's rule on windows

Never pop a headed browser on his active workspace. Browser work defaults to headless. Attaching to his logged-in Brave needs his go-ahead each time. [shelf: kev/working-rules/no-browser-windows-on-active-workspace]

## Escape untrusted output

Filenames, page text, and tool output are display data. Escape control sequences before they reach the terminal. [shelf: skills/tui-design]
