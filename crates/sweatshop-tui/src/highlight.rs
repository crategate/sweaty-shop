//! Syntax colors for the diff pane. syntect finds the scopes. The theme file
//! names the colors, so the widget code still holds none.

use std::sync::OnceLock;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// The classes the theme file has a slot for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Kw,
    Str,
    Comment,
    Num,
    Func,
    Typ,
    Op,
}

static SET: OnceLock<SyntaxSet> = OnceLock::new();

fn set() -> &'static SyntaxSet {
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn syntax(extension: &str) -> &'static SyntaxReference {
    let set = set();
    set.find_syntax_by_extension(extension).unwrap_or_else(|| set.find_syntax_plain_text())
}

/// Types a language spells in lowercase, Rust among them. Its syntax gives
/// `let` and `u32` one scope, so the word tells them apart.
const BUILTIN_TYPES: &[&str] = &["u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64", "bool", "char", "str"];

/// For each line, where each colored stretch starts and its class.
///
/// The lines are one file in order, so a string or a comment that runs across
/// lines keeps its color on every line of it. Every line starts with an entry
/// at 0, the class in effect there. A stretch with no class is `None`.
pub fn highlight(extension: &str, lines: &[&str]) -> Vec<Vec<(usize, Option<Token>)>> {
    let set = set();
    let mut state = ParseState::new(syntax(extension));
    let mut stack = ScopeStack::new();
    lines
        .iter()
        .map(|line| {
            // What a line opens with is what the last one closed with.
            let mut out = vec![(0usize, class(&stack, line, 0))];
            if let Ok(ops) = state.parse_line(line, set) {
                for (at, op) in ops {
                    let _ = stack.apply(&op);
                    // A pop at the end of a line covers nothing.
                    if at >= line.len() {
                        continue;
                    }
                    let token = class(&stack, line, at);
                    match out.last_mut() {
                        // Two scopes at one offset. The later one is in effect.
                        Some(last) if last.0 == at => last.1 = token,
                        Some(last) if last.1 != token => out.push((at, token)),
                        _ => {}
                    }
                }
            }
            out
        })
        .collect()
}

fn class(stack: &ScopeStack, line: &str, at: usize) -> Option<Token> {
    stack.as_slice().last().copied().and_then(|scope| classify(scope, word_at(line, at)))
}

/// The identifier that starts at `at`. Letters, digits, and underscores.
fn word_at(line: &str, at: usize) -> &str {
    let rest = line.get(at..).unwrap_or("");
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    &rest[..end]
}

/// A scope is one dotted path, such as `keyword.control.rust`. The most
/// specific reading wins.
fn classify(scope: Scope, word: &str) -> Option<Token> {
    let path = scope.build_string();
    let atoms: Vec<&str> = path.split('.').collect();
    let has = |part: &str| atoms.contains(&part);
    let pair = |a: &str, b: &str| atoms.windows(2).any(|w| w[0] == a && w[1] == b);
    let typ = has("entity") && pair("name", "type")
        || has("class")
        || has("struct")
        || has("interface")
        || has("enum")
        || has("support") && pair("support", "type")
        || has("storage") && pair("storage", "type") && BUILTIN_TYPES.contains(&word);
    if has("comment") {
        Some(Token::Comment)
    } else if has("string") || pair("escape", "constant") || pair("constant", "escape") {
        Some(Token::Str)
    } else if pair("constant", "numeric") {
        Some(Token::Num)
    } else if has("operator") || atoms.first() == Some(&"punctuation") {
        Some(Token::Op)
    } else if typ {
        Some(Token::Typ)
    } else if pair("constant", "language") || pair("storage", "modifier") || pair("variable", "language") || pair("storage", "type") || atoms.first() == Some(&"keyword") {
        Some(Token::Kw)
    } else if atoms.first() != Some(&"meta") && (has("function") || pair("name", "function")) {
        Some(Token::Func)
    } else {
        None
    }
}

/// The extension a path carries, without the dot.
pub fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(line: usize, out: &[Vec<(usize, Option<Token>)>]) -> Vec<Option<Token>> {
        out[line].iter().map(|(_, t)| *t).collect()
    }

    #[test]
    fn rust_lines_get_their_classes() {
        let lines = ["// a comment", "let n: u32 = 42; // trailing", "call(n);"];
        let out = highlight("rs", &lines);
        assert_eq!(out[0], vec![(0, Some(Token::Comment))], "a whole line comment is a comment to its end");
        assert_eq!(tokens(1, &out), vec![Some(Token::Kw), None, Some(Token::Op), None, Some(Token::Typ), None, Some(Token::Op), None, Some(Token::Num), Some(Token::Op), None, Some(Token::Comment)], "let is a keyword, u32 a type, 42 a number, the semicolon an operator");
        assert!(tokens(2, &out).contains(&Some(Token::Func)), "a call is a function. {:?}", out[2]);
        assert_eq!(out[1][0].0, 0, "every line starts with an entry at 0");
    }

    #[test]
    fn a_string_across_lines_stays_a_string() {
        let lines = ["r#\"opening", "still inside", "closing\"#;", "let x = 1;"];
        let out = highlight("rs", &lines);
        assert_eq!(out[1], vec![(0, Some(Token::Str))], "the middle line is inside the string");
        assert_eq!(tokens(3, &out)[0], Some(Token::Kw), "and the line after it is code again. {:?}", out[3]);
    }

    #[test]
    fn an_unknown_extension_is_plain_and_harmless() {
        let out = highlight("zzz-nope", &["just words"]);
        assert_eq!(out, vec![vec![(0, None)]]);
        assert_eq!(extension("src/lib.rs"), "rs");
        assert_eq!(extension("notes.txt"), "txt");
        assert_eq!(extension("Makefile"), "");
        assert_eq!(extension(".env"), "");
    }
}
