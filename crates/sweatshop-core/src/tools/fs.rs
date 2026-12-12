//! File tools. Reads are guarded, writes are checkpointed, and every change is
//! a diff the boss can read or undo.

use serde_json::{json, Value};

use super::{cap_end, or_return, resolve, secret_in, tool, write_checked, ToolCtx, ToolOutput, READ_BYTES, READ_LINES};

pub struct Read;

impl Read {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let Some(raw) = args["path"].as_str() else {
            return ToolOutput::error("read needs a path");
        };
        let path = or_return!(resolve(ctx, raw, false).await);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(_) => return ToolOutput::error(format!("{raw} does not exist. Use list_dir to look around.")),
        };
        if meta.is_dir() {
            return ToolOutput::error(format!("{raw} is a directory. Use list_dir."));
        }
        if meta.len() > 10_000_000 {
            return ToolOutput::error(format!("{raw} is {} MB, too large to read whole. Use search.", meta.len() / 1_000_000));
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => return ToolOutput::error(format!("could not read {raw}. {e}")),
        };
        if bytes.iter().take(8_192).any(|&b| b == 0) {
            return ToolOutput::ok(format!("[binary file, {} bytes]", bytes.len()), format!("read {raw}, binary"));
        }
        let text = String::from_utf8_lossy(&bytes);
        if let Some(reason) = secret_in(&ctx.shop, &text) {
            return ToolOutput::error(format!("Refused. {raw} holds {reason}. It is off limits to agents."));
        }
        let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
        let limit = (args["limit"].as_u64().unwrap_or(READ_LINES as u64) as usize).clamp(1, READ_LINES);
        let total = text.lines().count();
        let mut out = String::new();
        let mut shown = 0;
        for (i, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
            out.push_str(&format!("{:>5}\t{}\n", i + 1, line));
            shown += 1;
            if out.len() > READ_BYTES {
                break;
            }
        }
        let end = offset - 1 + shown;
        if end < total {
            out.push_str(&format!("[{} of {} lines. Read on from line {} with offset.]\n", end, total, end + 1));
        }
        if offset > 1 {
            out = format!("[lines {offset} to {end} of {total}]\n{out}");
        }
        ToolOutput::ok(cap_end(&out, READ_BYTES, "file"), format!("read {raw}, lines {offset} to {end} of {total}"))
    }
}

tool!(
    Read,
    "read",
    "Read a text file with line numbers. Up to 2000 lines or 50KB per call.",
    json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "Path, relative to the project root."},
            "offset": {"type": "integer", "description": "First line to show, 1 based."},
            "limit": {"type": "integer", "description": "How many lines to show."}
        },
        "required": ["path"]
    })
);

pub struct ListDir;

impl ListDir {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let raw = args["path"].as_str().unwrap_or(".");
        let path = or_return!(resolve(ctx, raw, false).await);
        if !path.is_dir() {
            return ToolOutput::error(format!("{raw} is not a directory."));
        }
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(e) => return ToolOutput::error(format!("could not list {raw}. {e}")),
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        let mut count = 0;
        for entry in entries.flatten() {
            count += 1;
            if count > 500 {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                dirs.push(format!("{name}/"));
            } else {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                files.push(format!("{name}  ({})", human(size)));
            }
        }
        dirs.sort();
        files.sort();
        let mut lines = dirs;
        lines.extend(files);
        if lines.is_empty() {
            return ToolOutput::ok("(empty directory)", format!("list {raw}, empty"));
        }
        let mut out = lines.join("\n");
        if count > 500 {
            out.push_str("\n[more than 500 entries, the rest were cut]");
        }
        ToolOutput::ok(out, format!("list {raw}, {} entries", lines.len()))
    }
}

// Hidden files are always listed. A missed dotfile has cost the boss before.
tool!(
    ListDir,
    "list_dir",
    "List a directory, hidden files included.",
    json!({
        "type": "object",
        "properties": {"path": {"type": "string", "description": "Directory, relative to the project root. Default the root."}}
    })
);

fn human(bytes: u64) -> String {
    match bytes {
        0..=999 => format!("{bytes} B"),
        1_000..=999_999 => format!("{} KB", bytes / 1_000),
        _ => format!("{} MB", bytes / 1_000_000),
    }
}

pub struct Write;

impl Write {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let (Some(raw), Some(content)) = (args["path"].as_str(), args["content"].as_str()) else {
            return ToolOutput::error("write needs a path and content");
        };
        let path = or_return!(resolve(ctx, raw, true).await);
        if path.is_dir() {
            return ToolOutput::error(format!("{raw} is a directory."));
        }
        let old = match std::fs::read(&path) {
            Ok(old) => old,
            Err(_) => Vec::new(),
        };
        let old_text = if old.is_empty() { String::new() } else { String::from_utf8_lossy(&old).into_owned() };
        if let Some(reason) = secret_in(&ctx.shop, &old_text) {
            return ToolOutput::error(format!("Refused. {raw} holds {reason}. It is off limits to agents."));
        }
        or_return!(write_checked(ctx, raw, &path, &old_text, content))
    }
}

tool!(
    Write,
    "write",
    "Create or overwrite a file. The old content is kept for undo.",
    json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "Path, relative to the project root."},
            "content": {"type": "string", "description": "The whole new content of the file."}
        },
        "required": ["path", "content"]
    })
);

pub struct Edit;

impl Edit {
    async fn run(&self, ctx: &ToolCtx, args: Value) -> ToolOutput {
        let (Some(raw), Some(old_string), Some(new_string)) =
            (args["path"].as_str(), args["old_string"].as_str(), args["new_string"].as_str())
        else {
            return ToolOutput::error("edit needs a path, old_string, and new_string");
        };
        if old_string.is_empty() {
            return ToolOutput::error("old_string is empty. Use write for a new file.");
        }
        let path = or_return!(resolve(ctx, raw, true).await);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => return ToolOutput::error(format!("{raw} does not exist. Use write to create it.")),
        };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(reason) = secret_in(&ctx.shop, &text) {
            return ToolOutput::error(format!("Refused. {raw} holds {reason}. It is off limits to agents."));
        }
        let count = text.matches(old_string).count();
        if count == 0 {
            return ToolOutput::error(format!("old_string is not in {raw}. Read the file and copy the exact text, spaces included."));
        }
        let replace_all = args["replace_all"].as_bool().unwrap_or(false);
        if count > 1 && !replace_all {
            return ToolOutput::error(format!(
                "old_string matches {count} places in {raw}. Add the lines around it until it is unique, or set replace_all."
            ));
        }
        let new_text = if replace_all { text.replace(old_string, new_string) } else { text.replacen(old_string, new_string, 1) };
        let out = or_return!(write_checked(ctx, raw, &path, &text, &new_text));
        ToolOutput {
            summary: format!("edit {raw}  +{} -{}", out.change.as_ref().map(|c| c.added).unwrap_or(0), out.change.as_ref().map(|c| c.removed).unwrap_or(0)),
            ..out
        }
    }
}

tool!(
    Edit,
    "edit",
    "Replace an exact string in a file. The old text must match once.",
    json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "Path, relative to the project root."},
            "old_string": {"type": "string", "description": "The exact text to replace, spaces and indentation included."},
            "new_string": {"type": "string", "description": "What replaces it."},
            "replace_all": {"type": "boolean", "description": "Replace every match. Default false."}
        },
        "required": ["path", "old_string", "new_string"]
    })
);
