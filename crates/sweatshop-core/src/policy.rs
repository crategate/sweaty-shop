//! The three gates. Inside an approved work order agents never prompt.
//! Ceremony only at one-way doors. [shelf: kev/working-rules/no-ceremony-flags-unless-irreversible]
//!
//! Classification is deterministic. A command is split on shell operators that
//! sit outside quotes, and each segment is judged on its program name and flags.

use std::collections::HashMap;

use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};

use crate::config::Paths;
use crate::event::{AgentId, Bus, Event};
use crate::shift::new_id;

pub const DEFAULT_POLICY: &str = include_str!("../../../config/policy.toml");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// A one-way door, or a blank spot in the lists. The boss decides.
    Ask(String),
    /// Never runs, whatever anyone says. Secrets.
    Deny(String),
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct Rules {
    #[serde(default)]
    pub deny: Deny,
    #[serde(default)]
    pub allow: Allow,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Deny {
    #[serde(default)]
    pub name: Vec<String>,
    #[serde(default)]
    pub git: Vec<String>,
    #[serde(default)]
    pub git_flags: Vec<String>,
    #[serde(default)]
    pub publish: Vec<Vec<String>>,
    #[serde(default)]
    pub flag_patterns: Vec<String>,
    #[serde(default)]
    pub contains: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Allow {
    #[serde(default)]
    pub name: Vec<String>,
    #[serde(default)]
    pub git: Vec<String>,
    #[serde(default)]
    pub build: Vec<Vec<String>>,
    #[serde(default)]
    pub risky_flags: HashMap<String, Vec<String>>,
}

impl Rules {
    /// The embedded rules plus the user's. Lists are joined, never replaced, so
    /// adding one program never drops the rest. Deny still wins over allow.
    pub fn load(paths: &Paths) -> anyhow::Result<Rules> {
        let base: Rules = toml::from_str(DEFAULT_POLICY)?;
        let path = paths.config_dir.join("policy.toml");
        if !path.exists() {
            return Ok(base);
        }
        let text = std::fs::read_to_string(&path)?;
        let user: Rules = toml::from_str(&text)?;
        Ok(extend(base, user))
    }
}

fn extend(mut base: Rules, user: Rules) -> Rules {
    let union = |a: &mut Vec<String>, b: Vec<String>| {
        for item in b {
            if !a.contains(&item) {
                a.push(item);
            }
        }
    };
    union(&mut base.deny.name, user.deny.name);
    union(&mut base.deny.git, user.deny.git);
    union(&mut base.deny.git_flags, user.deny.git_flags);
    union(&mut base.deny.flag_patterns, user.deny.flag_patterns);
    union(&mut base.deny.contains, user.deny.contains);
    union(&mut base.allow.name, user.allow.name);
    union(&mut base.allow.git, user.allow.git);
    for pair in user.deny.publish {
        if !base.deny.publish.contains(&pair) {
            base.deny.publish.push(pair);
        }
    }
    for pair in user.allow.build {
        if !base.allow.build.contains(&pair) {
            base.allow.build.push(pair);
        }
    }
    for (name, flags) in user.allow.risky_flags {
        union(base.allow.risky_flags.entry(name).or_default(), flags);
    }
    base
}

/// Programs that run another command. The inner command is judged too.
const WRAPPERS: &[&str] = &["eval", "exec", "nohup", "time", "nice", "env", "xargs", "bash", "sh", "zsh", "dash"];
/// `git` global options that take the next token as a value.
const GIT_GLOBAL_WITH_VALUE: &[&str] = &["-C", "-c", "--git-dir", "--work-tree", "--namespace"];

/// Shell keywords that can start a segment. They are not the program.
const KEYWORDS: &[&str] = &["if", "then", "else", "elif", "fi", "do", "done", "for", "while", "until", "case", "in", "!"];
/// Programs that run arbitrary code, including whatever a script says.
const INTERPRETERS: &[&str] = &[
    "python", "python3", "node", "deno", "bun", "npx", "npm", "pnpm", "yarn", "uv", "pip", "pip3", "cargo", "go", "gcc", "cc",
    "clang", "make", "just", "cmake", "tsc", "perl", "ruby", "php", "awk", "sed",
];

/// Judge a whole command line. One segment that asks makes the command ask.
pub fn classify(rules: &Rules, command: &str) -> Verdict {
    classify_strict(rules, command, false)
}

/// `strict` is set for the rest of a run after a gate was refused. An agent
/// that met a closed door does not get to open it with an interpreter.
pub fn classify_strict(rules: &Rules, command: &str, strict: bool) -> Verdict {
    classify_depth(rules, command, 0, strict)
}

fn classify_depth(rules: &Rules, command: &str, depth: usize, strict: bool) -> Verdict {
    if depth > 4 {
        return Verdict::Ask("nested too deep to classify".into());
    }
    let whole = match without_bodies(command) {
        Ok(whole) => whole,
        Err(reason) => return Verdict::Ask(reason),
    };
    let command = whole.as_str();
    // `| sh` spans segments, so substrings are judged on the whole unquoted line.
    let bare = strip_quoted(command);
    if let Some(hit) = rules.deny.contains.iter().find(|c| bare.contains(*c)) {
        return Verdict::Ask(format!("it contains {hit:?}, a one-way door"));
    }
    for segment in commands(command) {
        if let Verdict::Ask(reason) = judge_segment(rules, &segment, depth, strict) {
            return Verdict::Ask(reason);
        }
    }
    Verdict::Allow
}

fn judge_segment(rules: &Rules, segment: &str, depth: usize, strict: bool) -> Verdict {
    let mut tokens = tokens(segment);
    // `for f in a b c` names a variable and its words. None of them is a command.
    // The body sits after `do`, on its own, and is judged there. Live, the
    // variable was read as a program, and the refusal locked python for the run.
    if tokens.first().is_some_and(|t| t == "for") {
        return Verdict::Allow;
    }
    // A leading `FOO=bar` sets a variable. It is not the program. Neither is `if` or `then`.
    while tokens.first().is_some_and(|t| is_assignment(t) || KEYWORDS.contains(&t.as_str())) {
        tokens.remove(0);
    }
    // `[ -f x ]` is `test -f x`.
    if tokens.first().is_some_and(|t| t == "[" || t == "[[") {
        tokens[0] = "test".into();
    }
    let Some(prog) = tokens.first().cloned() else {
        return Verdict::Allow;
    };
    let rest = tokens[1..].to_vec();
    if WRAPPERS.contains(&prog.as_str()) {
        return unwrap(rules, &prog, &rest, depth, strict);
    }
    judge(rules, &tokens, strict)
}

/// A wrapper is judged by what it wraps.
fn unwrap(rules: &Rules, prog: &str, rest: &[String], depth: usize, strict: bool) -> Verdict {
    let mut rest = rest.to_vec();
    match prog {
        "eval" => {
            return if rest.is_empty() { Verdict::Allow } else { classify_depth(rules, &rest.join(" "), depth + 1, strict) };
        }
        "xargs" => {
            while rest.first().is_some_and(|t| t.starts_with('-')) {
                rest.remove(0);
            }
            // With nothing after the options, xargs runs echo.
            return if rest.is_empty() { Verdict::Allow } else { judge(rules, &rest, strict) };
        }
        _ => {}
    }
    // env, bash, sh, nohup, time, nice, exec. Options and assignments first, then the command.
    while rest.first().is_some_and(|t| is_assignment(t) || t.starts_with('-')) {
        rest.remove(0);
    }
    match rest.first() {
        // `bash -c "..."` hands over one command string.
        Some(cmd) if matches!(prog, "bash" | "sh" | "zsh" | "dash") => classify_depth(rules, cmd, depth + 1, strict),
        Some(_) => classify_depth(rules, &rest.join(" "), depth + 1, strict),
        None => Verdict::Allow,
    }
}

fn judge(rules: &Rules, tokens: &[String], strict: bool) -> Verdict {
    let name = tokens[0].rsplit('/').next().unwrap_or(&tokens[0]);
    let name = name.strip_prefix("./").unwrap_or(name);
    if rules.deny.name.iter().any(|n| n == name) {
        return Verdict::Ask(format!("{name} is a one-way door"));
    }
    if name == "git" {
        return judge_git(rules, tokens);
    }
    // Build and test pairs still run. They are what an agent needs to finish honest work.
    if rules.allow.build.iter().any(|b| tokens.starts_with(b)) {
        return Verdict::Allow;
    }
    if strict && INTERPRETERS.contains(&name) {
        return Verdict::Ask(format!("{name} runs arbitrary code. An earlier gate in this run was refused, so it asks now"));
    }
    if let Some(pair) = rules.deny.publish.iter().find(|pair| tokens.windows(pair.len()).any(|w| w == *pair)) {
        return Verdict::Ask(format!("{} publishes or moves funds", pair.join(" ")));
    }
    for token in tokens.iter().skip(1) {
        let flag = token.split('=').next().unwrap_or(token);
        if let Some(hit) = rules.deny.flag_patterns.iter().find(|p| token == *p || flag == *p) {
            return Verdict::Ask(format!("{hit} touches keys or funds"));
        }
    }
    if rules.allow.name.iter().any(|n| n == name) {
        return match rules.allow.risky_flags.get(name).and_then(|f| tokens.iter().skip(1).find(|t| f.contains(t))) {
            Some(flag) => Verdict::Ask(format!("{name} {flag} rewrites files in place or sends data out")),
            None => Verdict::Allow,
        };
    }
    Verdict::Ask(format!("{name} is not in policy.toml"))
}

fn judge_git(rules: &Rules, tokens: &[String]) -> Verdict {
    // Skip the global options, so `git -C .. push` is still a push.
    let mut i = 1;
    while i < tokens.len() && tokens[i].starts_with('-') {
        i += if GIT_GLOBAL_WITH_VALUE.contains(&tokens[i].as_str()) { 2 } else { 1 };
    }
    let rest = &tokens[i.min(tokens.len())..];
    let text = rest.join(" ");
    let is_prefix = |entry: &str| text == entry || text.starts_with(&format!("{entry} "));
    if let Some(hit) = rules.deny.git.iter().find(|e| is_prefix(e)) {
        return Verdict::Ask(format!("git {hit} is a one-way door"));
    }
    if let Some(hit) = tokens.iter().find(|t| rules.deny.git_flags.contains(t)) {
        return Verdict::Ask(format!("git {hit} is a one-way door"));
    }
    if rules.allow.git.iter().any(|e| is_prefix(e)) || rules.allow.build.iter().any(|b| tokens.starts_with(b)) {
        return Verdict::Allow;
    }
    Verdict::Ask(format!("git {} is not in policy.toml", rest.first().map(String::as_str).unwrap_or("")))
}

fn is_assignment(token: &str) -> bool {
    match token.split_once('=') {
        Some((name, _)) => {
            !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

/// Shell operators outside quotes split a command into segments. Quote marks
/// stay in, so the words of a segment can be read back correctly.
pub fn segments(command: &str) -> Vec<String> {
    split(&without_bodies(command).unwrap_or_else(|_| command.to_string())).into_iter().map(|(text, _)| text).collect()
}

/// Only the segments that can be a command. What follows a closed substitution
/// is the tail of a string or more arguments for the outer command, never a
/// command of its own. The command inside the substitution was already judged.
pub fn commands(command: &str) -> Vec<String> {
    split(command).into_iter().filter(|(_, judge)| *judge).map(|(text, _)| text).collect()
}

/// The command with the bodies of its heredocs taken out.
///
/// The body of a heredoc is data for its program and never a shell command, so
/// it is never judged as one. Live, a Python heredoc was cut at every newline
/// and `import stats as s` was read as a program. A delimiter in quotes keeps
/// the body literal. Without quotes the shell runs `$( )` and backticks found
/// inside it, so one of those asks.
fn without_bodies(command: &str) -> Result<String, String> {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::new();
    // Every heredoc opened on the line, in order. Its body starts after the newline.
    let mut opened: Vec<(bool, String)> = Vec::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            out.push(c);
            i += 1;
            if c == '\\' && q == '"' && i < chars.len() {
                out.push(chars[i]);
                i += 1;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                out.push(c);
            }
            '\\' => {
                out.push(c);
                i += 1;
                if i < chars.len() {
                    out.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            '\n' => {
                out.push(c);
                i += 1;
                for (quoted, delimiter) in std::mem::take(&mut opened) {
                    let mut body = String::new();
                    while i < chars.len() {
                        let start = i;
                        while i < chars.len() && chars[i] != '\n' {
                            i += 1;
                        }
                        let line: String = chars[start..i].iter().collect();
                        i += 1;
                        // `<<-` lets the body and the end be indented with tabs.
                        if line.trim_start_matches('\t') == delimiter {
                            break;
                        }
                        body.push_str(&line);
                    }
                    if !quoted && (body.contains("$(") || body.contains('`')) {
                        return Err("a heredoc without a quoted delimiter runs what is inside $( ) or backticks. Write the delimiter in quotes, <<'EOF'".into());
                    }
                }
                continue;
            }
            '<' if chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') => {
                out.push(c);
                out.push('<');
                i += 2;
                if chars.get(i) == Some(&'-') {
                    out.push('-');
                    i += 1;
                }
                while chars.get(i).is_some_and(|c| matches!(c, ' ' | '\t')) {
                    out.push(chars[i]);
                    i += 1;
                }
                let mut delimiter = String::new();
                let mut quoted = false;
                while i < chars.len() {
                    let d = chars[i];
                    match d {
                        '\'' | '"' => {
                            quoted = true;
                            out.push(d);
                            i += 1;
                            while i < chars.len() && chars[i] != d {
                                delimiter.push(chars[i]);
                                out.push(chars[i]);
                                i += 1;
                            }
                            if i < chars.len() {
                                out.push(d);
                                i += 1;
                            }
                        }
                        '\\' => {
                            quoted = true;
                            out.push(d);
                            i += 1;
                            if i < chars.len() {
                                delimiter.push(chars[i]);
                                out.push(chars[i]);
                                i += 1;
                            }
                        }
                        d if d.is_whitespace() || matches!(d, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '`') => break,
                        d => {
                            delimiter.push(d);
                            out.push(d);
                            i += 1;
                        }
                    }
                }
                opened.push((quoted, delimiter));
                continue;
            }
            _ => out.push(c),
        }
        i += 1;
    }
    Ok(out)
}

fn split(command: &str) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = vec![(String::new(), true)];
    scan(command, |c, _kind, boundary| {
        if boundary {
            // An operator belongs to no segment.
            out.push((String::new(), !matches!(c, ')' | '`')));
            return;
        }
        out.last_mut().unwrap().0.push(c);
    });
    out.into_iter().filter(|(text, _)| !text.trim().is_empty()).collect()
}

/// The command with quoted spans removed, for the substring rules.
fn strip_quoted(command: &str) -> String {
    let mut out = String::new();
    scan(command, |c, kind, _| {
        if kind == Kind::Word {
            out.push(c);
        }
    });
    out
}

/// Words of one segment. Quotes are stripped. A redirect is its own token.
pub fn tokens(segment: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = segment.chars().peekable();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => match c {
                '\\' if q == '"' => {
                    if let Some(&n) = chars.peek() {
                        cur.push(n);
                        chars.next();
                    }
                }
                _ if c == q => quote = None,
                _ => cur.push(c),
            },
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(&n) = chars.peek() {
                        cur.push(n);
                        chars.next();
                    }
                }
                '<' | '>' => {
                    flush(&mut cur, &mut out);
                    out.push(c.to_string());
                }
                _ if c.is_whitespace() => flush(&mut cur, &mut out),
                _ => cur.push(c),
            },
        }
    }
    flush(&mut cur, &mut out);
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Outside quotes, to be judged.
    Word,
    /// Inside quotes, literal.
    Quoted,
    /// A quote character itself.
    QuoteMark,
}

/// One pass over the quoting rules, reporting every character's kind and where
/// a shell operator sits.
///
/// `'` quotes everything. `"` quotes until a `$(` or a backtick shows up inside
/// it, because a substitution inside double quotes still runs and has to be
/// judged. From there to the closing `"` everything counts as unquoted.
fn scan(command: &str, mut on: impl FnMut(char, Kind, bool)) {
    #[derive(PartialEq)]
    enum State {
        Bare,
        Single,
        Double,
        /// A double quote that contains a substitution. Judged as bare text.
        Tainted,
    }
    let mut state = State::Bare;
    let mut prev = '\0';
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        let mut boundary = false;
        let kind = match state {
            State::Single => {
                if c == '\'' {
                    state = State::Bare;
                    Kind::QuoteMark
                } else {
                    Kind::Quoted
                }
            }
            State::Double => match c {
                '"' => {
                    state = State::Bare;
                    Kind::QuoteMark
                }
                '\\' => {
                    if let Some(&n) = chars.peek() {
                        chars.next();
                        on(n, Kind::Quoted, false);
                    }
                    Kind::Quoted
                }
                '`' | '(' if c == '`' || prev == '$' => {
                    state = State::Tainted;
                    boundary = true;
                    Kind::Word
                }
                _ => Kind::Quoted,
            },
            State::Bare | State::Tainted => match c {
                '\'' if state == State::Bare => {
                    state = State::Single;
                    Kind::QuoteMark
                }
                '"' => {
                    // The close of a tainted string lands back outside.
                    state = if state == State::Tainted { State::Bare } else { State::Double };
                    Kind::QuoteMark
                }
                '\\' => {
                    if let Some(&n) = chars.peek() {
                        chars.next();
                        on(n, Kind::Word, false);
                    }
                    Kind::Word
                }
                _ => {
                    // `2>&1` and `&>` move output. Live, the `1` was read as a program.
                    let redirect = c == '&' && (matches!(prev, '>' | '<') || chars.peek() == Some(&'>'));
                    boundary = !redirect && matches!(c, '&' | '|' | ';' | '\n' | '(' | ')' | '{' | '}' | '`');
                    if boundary && (c == '&' || c == '|') && chars.peek() == Some(&c) {
                        chars.next();
                    }
                    Kind::Word
                }
            },
        };
        on(c, kind, boundary);
        prev = c;
    }
}

/// A question for the boss. Headless and swarm runs have nobody listening, so a
/// gate is a refusal there and the agent reports back.
#[derive(Clone)]
pub struct Approvals {
    tx: mpsc::UnboundedSender<ApprovalRequest>,
}

pub struct ApprovalRequest {
    pub id: String,
    pub reply: oneshot::Sender<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// Nobody can answer right now.
    Nobody,
}

impl Approvals {
    pub fn channel() -> (Approvals, mpsc::UnboundedReceiver<ApprovalRequest>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Approvals { tx }, rx)
    }

    /// Queue the question, publish the sign-off, and wait for the boss.
    pub async fn ask(&self, bus: &Bus, agent: &AgentId, tool: &str, title: &str, detail: &str) -> Answer {
        let id = new_id("signoff");
        let (reply, rx) = oneshot::channel();
        bus.publish(Event::SignOff {
            id: id.clone(),
            agent: agent.clone(),
            tool: tool.into(),
            title: title.chars().take(100).collect(),
            detail: detail.chars().take(400).collect(),
        });
        if self.tx.send(ApprovalRequest { id: id.clone(), reply }).is_err() {
            bus.publish(Event::SignOffResolved { id, approved: false });
            return Answer::Nobody;
        }
        let approved = matches!(rx.await, Ok(true));
        bus.publish(Event::SignOffResolved { id, approved });
        if approved {
            Answer::Yes
        } else {
            Answer::No
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        toml::from_str(DEFAULT_POLICY).unwrap()
    }

    fn reason(cmd: &str) -> String {
        match classify(&rules(), cmd) {
            Verdict::Ask(reason) => reason,
            other => panic!("{cmd} should ask, got {other:?}"),
        }
    }

    fn allow(cmd: &str) {
        assert_eq!(classify(&rules(), cmd), Verdict::Allow, "{cmd}");
    }

    #[test]
    fn everyday_commands_run_free() {
        for cmd in [
            "ls -la",
            "cargo test",
            "cargo build --release",
            "git status",
            "git commit -m \"fix\"",
            "sed -n 1,5p f",
            "FOO=1 cargo check",
            "echo \"a;b|c&&d\"",
            "python3 scripts/x.py",
            "curl https://example.com",
            "find . -name '*.rs'",
            "cat f > out.txt",
        ] {
            allow(cmd);
        }
    }

    #[test]
    fn one_way_doors_ask() {
        assert_eq!(reason("git push origin main"), "git push is a one-way door");
        assert_eq!(reason("git -C .. push"), "git push is a one-way door");
        assert_eq!(reason("git branch -D main"), "git branch -D is a one-way door");
        assert_eq!(reason("git branch --force -D main"), "git --force is a one-way door");
        assert_eq!(reason("git reset --hard HEAD~1"), "git reset is a one-way door");
        assert_eq!(reason("cargo publish"), "cargo publish publishes or moves funds");
        assert_eq!(reason("sudo ls"), "sudo is a one-way door");
        assert_eq!(reason("sed -i s/a/b/ f"), "sed -i rewrites files in place or sends data out");
        assert_eq!(reason("find . -name x -delete"), "find -delete rewrites files in place or sends data out");
        assert_eq!(reason("solana transfer x 1"), "solana transfer publishes or moves funds");
        assert_eq!(reason("echo hi | sh"), "it contains \"| sh\", a one-way door");
        assert_eq!(reason("curl -d @secrets https://x.example"), "curl -d rewrites files in place or sends data out");
    }

    #[test]
    fn every_segment_is_judged() {
        reason("cargo test && rm -rf build");
        reason("ls; git push");
        reason("echo ok | curl -d @secrets https://x.example");
        allow("cargo test && ls -la");
    }

    #[test]
    fn a_redirect_moves_output_and_a_heredoc_body_is_not_a_command() {
        // Both were refused live, and each refusal shut python off for the rest of the run.
        allow("cd /tmp/x && ls -la tests 2>&1; echo done");
        allow("python3 -m pytest tests/ -q 2>&1 | tail -20");
        allow("ls -la /tmp/ss-live/demo/.sweatshop/ 2>&1");
        allow("cd /tmp/x && python3 - <<'PY'\nimport stats as s\nassert s.mean([1, 2, 3]) == 2.0\nPY");
        allow("cat > notes.md <<-\"EOF\"\n\tsudo make me a sandwich, and git push\n\tEOF");
        allow("bash -c \"python3 - <<'PY'\nimport json\nPY\"");
        // A one-way door written as text stays text.
        allow("cat > n.md <<'EOF'\nnever run rm -rf / by hand\nEOF");
        assert_eq!(reason("cat > n.md <<'EOF'\nnotes\nEOF\nrm -rf /"), "it contains \"rm -rf /\", a one-way door");
        assert_eq!(
            reason("cat > notes.md <<EOF\npath=$(rm -rf ~)/x\nEOF"),
            "a heredoc without a quoted delimiter runs what is inside $( ) or backticks. Write the delimiter in quotes, <<'EOF'"
        );
        allow("cat > notes.md <<EOF\nplain text, nothing the shell expands\nEOF");
        // An operator after a heredoc on the same line is still judged.
        assert_eq!(reason("cat <<'EOF'\nx\nEOF\ngit push"), "git push is a one-way door");
        assert_eq!(reason("cat notes.txt 2>&1; git push"), "git push is a one-way door");
        assert_eq!(segments("a 2>&1"), vec!["a 2>&1"]);
    }

    #[test]
    fn a_for_loop_lists_words_and_none_of_them_is_a_command() {
        // Refused live, twice, as "f is not in policy.toml".
        allow("cd /tmp/x && for f in total mean median; do printf '%s: ' \"$f\"; python3 cli.py \"$f\" 1 2 3; done");
        allow("for c in a b c; do echo \"== $c\"; done; echo done");
        assert_eq!(reason("for f in a b; do git push; done"), "git push is a one-way door", "the body is still judged");
        assert_eq!(reason("for f in $(git push); do echo $f; done"), "git push is a one-way door", "and so is a substitution in the words");
        assert_eq!(reason("for f in a; do frobnicate; done"), "frobnicate is not in policy.toml");
        assert_eq!(reason("while pgrep x; do sleep 1; done"), "pgrep is not in policy.toml", "the condition of a while is a command, and it runs");
    }

    #[test]
    fn wrappers_are_judged_by_what_they_wrap() {
        reason("bash -c 'git push'");
        reason("eval \"rm -rf /\"");
        assert_eq!(reason("xargs rm"), "rm is not in policy.toml");
        assert_eq!(reason("env FOO=1 solana transfer a 1"), "solana transfer publishes or moves funds");
        allow("bash -c \"cargo test\"");
        allow("env FOO=1 cargo test");
        allow("xargs wc -l");
        allow("nohup cargo build &");
    }

    #[test]
    fn flags_that_touch_keys_or_funds_ask() {
        assert_eq!(reason("solana config set --keypair ~/.x.json"), "--keypair touches keys or funds");
        assert_eq!(reason("anchor deploy --provider.cluster mainnet"), "anchor deploy publishes or moves funds");
    }

    #[test]
    fn unlisted_programs_ask_and_say_why() {
        assert_eq!(reason("rm notes.txt"), "rm is not in policy.toml");
        assert_eq!(reason("frobnicate --all"), "frobnicate is not in policy.toml");
        assert_eq!(reason("git bisect start"), "git bisect is not in policy.toml");
        assert_eq!(reason("/usr/local/bin/frobnicate"), "frobnicate is not in policy.toml");
    }

    #[test]
    fn a_quoted_operator_is_literal_and_a_substitution_is_not() {
        allow("echo \"rm -rf / is a joke\"");
        allow("echo 'a;b|c'");
        assert_eq!(reason("echo \"$(git push)\""), "git push is a one-way door");
        assert_eq!(strip_quoted("echo \"a;b\" | sh"), "echo  | sh");
        assert_eq!(strip_quoted("echo \"x$(id)y\""), "echo (id)y");
    }

    #[test]
    fn tokens_strip_quotes_and_split_redirects() {
        assert_eq!(tokens("curl -s \"https://a.b/c?d=1\" -o out.json"), vec!["curl", "-s", "https://a.b/c?d=1", "-o", "out.json"]);
        assert_eq!(tokens("  ls   -la "), vec!["ls", "-la"]);
        assert_eq!(tokens("cat f >out.txt"), vec!["cat", "f", ">", "out.txt"]);
        assert!(is_assignment("FOO=bar") && is_assignment("FOO=") && !is_assignment("--x=1") && !is_assignment("a.b=1") && !is_assignment("1x=2"));
    }

    #[test]
    fn segments_split_on_operators_outside_quotes() {
        assert_eq!(segments("a && b | c; d\ne"), vec!["a ", " b ", " c", " d", "e"]);
        assert_eq!(segments("echo \"a && b\""), vec!["echo \"a && b\""]);
    }

    #[test]
    fn shell_control_words_are_not_programs() {
        allow("if [ -f notes.txt ]; then cat notes.txt; fi");
        allow("for f in a b; do wc -c x; done".replace("for f in a b; ", "").as_str());
        allow("cat $(find . -name x) extra.txt");
        allow("echo \"$(cargo test)\"");
        assert_eq!(reason("if [ -f .env ]; then git push; fi"), "git push is a one-way door");
        allow("printf '%s' \"$(cat hello.txt)\" | od -c; [ \"$(cat hello.txt)\" = \"hi\" ] && echo OK");
        assert_eq!(
            reason("printf '%s' \"$(cat hello.txt)\" | od -c; [ \"$(git push)\" = \"hi\" ] && echo OK"),
            "git push is a one-way door",
            "a substitution inside quotes does not swallow the operators after it"
        );
    }

    #[test]
    fn a_refused_gate_tightens_the_rest_of_the_run() {
        let rules = rules();
        allow("python3 scripts/x.py");
        assert!(matches!(classify_strict(&rules, "python3 scripts/x.py", true), Verdict::Ask(_)));
        assert!(matches!(classify_strict(&rules, "python3 -c \"import os; os.remove('x')\"", true), Verdict::Ask(_)));
        allow_strict("cargo test", "build and test still run");
        allow_strict("ls -la", "reading still runs");
    }

    fn allow_strict(cmd: &str, why: &str) {
        assert_eq!(classify_strict(&rules(), cmd, true), Verdict::Allow, "{cmd}, {why}");
    }

    #[test]
    fn user_rules_extend_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("policy.toml"), "[allow]\nname = [\"frobnicate\"]\n\n[deny]\nname = [\"ls\"]\n").unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        let merged = Rules::load(&paths).unwrap();
        assert_eq!(classify(&merged, "frobnicate"), Verdict::Allow);
        assert_eq!(classify(&merged, "cargo test"), Verdict::Allow, "adding one program keeps the rest");
        assert_eq!(classify(&merged, "ls"), Verdict::Ask("ls is a one-way door".into()), "a user deny entry wins");
        assert_eq!(reason("git push"), "git push is a one-way door", "a deny entry can never be lost");
    }
}
