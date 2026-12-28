//! Signature help: which call the cursor is inside, and which argument.
//!
//! A pure function of the document's text and an LSP position, like
//! [`crate::assist`]. The call is found by a forward scan up to the cursor
//! that skips what crush-frontend's lexer skips: strings, `//` and `#`
//! comments, and polyglot bodies (`@python { ... }`, scanned with that
//! language's own comments and quotes). Braces scope it, so a lambda body
//! inside the arguments does not lose the call around it, and a `;` or a
//! block ends any call left open before it.

use crate::assist::byte_col;
use crate::{catalog, keywords};
use tower_lsp::lsp_types::{
    Documentation, MarkupContent, MarkupKind, ParameterInformation, ParameterLabel, Position,
    SignatureHelp, SignatureInformation,
};

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The byte offset of `pos` in `content`, clamped to the end.
fn offset_of(content: &str, pos: Position) -> usize {
    let mut start = 0;
    for (n, line) in content.split_inclusive('\n').enumerate() {
        if n == pos.line as usize {
            let text = line.trim_end_matches(['\n', '\r']);
            return start + byte_col(text, pos.character);
        }
        start += line.len();
    }
    content.len()
}

enum Open {
    /// A `(` with the callee name before it and the commas seen so far.
    Call {
        name: String,
        commas: u32,
    },
    /// A `(` that is not a call we know how to help with (grouping, `fn` def),
    /// or a `[`.
    Paren,
    Brace,
}

/// The dotted name that ends at byte `end` of `text`, if it is a call.
fn callee(text: &str, end: usize) -> Option<String> {
    let start = text[..end]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c) || *c == '.')
        .last()
        .map(|(i, _)| i)?;
    let name = &text[start..end];
    if name.starts_with('.') || name.ends_with('.') {
        return None;
    }
    // `fn name(` is a definition, not a call.
    let before = text[..start].trim_end();
    let prev = before
        .rsplit(|c: char| !is_ident(c))
        .next()
        .unwrap_or_default();
    if keywords::find(prev).is_some_and(|k| k.word == "fn") {
        return None;
    }
    // A keyword followed by `(` (`if (x)`, `while (y)`) is not a call.
    if !name.contains('.') && keywords::find(name).is_some() {
        return None;
    }
    Some(name.to_string())
}

/// `@name`s the lexer never treats as a polyglot block (imports and
/// annotations); crush-frontend's `IMPORT_KEYWORDS`.
const NOT_POLYGLOT: &[&str] = &[
    "mcp",
    "cap",
    "lang",
    "git",
    "http",
    "file",
    "module",
    "invariant",
    "exhaustive-match-sites",
    "errors",
    "reads",
    "writes",
    "does-not-write",
    "covers",
    "relies-on",
    "complexity",
    "wip",
    "temporary",
    "decision",
    "invalidates",
    "must-call-before",
    "must-call-after",
    "kind",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comments {
    Slash,
    Hash,
    HashAtWordStart,
    None,
}

/// The comment style of a polyglot body, as crush-frontend's lexer has it.
fn comments_of(lang: &str) -> Comments {
    match lang {
        "javascript" | "js" | "typescript" | "ts" | "jsx" | "tsx" | "rust" | "rs" | "c" | "cpp"
        | "cxx" | "go" | "zig" | "dart" | "java" => Comments::Slash,
        "python" | "py" => Comments::Hash,
        "bash" | "sh" | "zsh" | "shell" => Comments::HashAtWordStart,
        _ => Comments::None,
    }
}

/// A scan over the characters of the text before the cursor.
struct Scan {
    cs: Vec<(usize, char)>,
    i: usize,
}

impl Scan {
    fn peek(&self, k: usize) -> Option<char> {
        self.cs.get(self.i + k).map(|(_, c)| *c)
    }

    fn skip_line(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\n' {
                break;
            }
            self.i += 1;
        }
    }

    /// Past a quoted run starting at the quote, honouring backslash escapes
    /// and `"""`/`'''`. To the end when it never closes.
    fn skip_quoted(&mut self) {
        let q = self.peek(0).unwrap_or('"');
        let triple = q != '`' && self.peek(1) == Some(q) && self.peek(2) == Some(q);
        self.i += if triple { 3 } else { 1 };
        while let Some(c) = self.peek(0) {
            self.i += 1;
            if c == '\\' {
                self.i += 1;
            } else if c == q && (!triple || (self.peek(0) == Some(q) && self.peek(1) == Some(q))) {
                if triple {
                    self.i += 2;
                }
                return;
            }
        }
    }

    fn skip_block_comment(&mut self) {
        self.i += 2;
        while let Some(c) = self.peek(0) {
            self.i += 1;
            if c == '*' && self.peek(0) == Some('/') {
                self.i += 1;
                return;
            }
        }
    }

    /// At `@`: when this is a polyglot block (`@python[deps] -> out { ... }`),
    /// moves past its body, scanned as the lexer does: brace depth, quotes,
    /// and the language's own comments. Otherwise moves past the `@name`.
    fn skip_at(&mut self) {
        self.i += 1;
        let start = self.i;
        while self
            .peek(0)
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            self.i += 1;
        }
        let lang: String = self.cs[start..self.i].iter().map(|(_, c)| *c).collect();
        if lang.is_empty() || NOT_POLYGLOT.contains(&lang.as_str()) {
            return;
        }
        let after_name = self.i;
        let mut j = self.i;
        let at = |j: usize| self.cs.get(j).map(|(_, c)| *c);
        let skip_ws = |mut j: usize| {
            while at(j).is_some_and(char::is_whitespace) {
                j += 1;
            }
            j
        };
        j = skip_ws(j);
        if at(j) == Some('[') {
            while at(j).is_some_and(|c| c != ']' && c != '{' && c != '\n') {
                j += 1;
            }
            j = skip_ws(j + 1);
        }
        if at(j) == Some('-') && at(j + 1) == Some('>') {
            while at(j).is_some_and(|c| c != '{' && c != '\n') {
                j += 1;
            }
        }
        j = skip_ws(j);
        if at(j) != Some('{') {
            self.i = after_name;
            return;
        }
        let comments = comments_of(&lang);
        self.i = j + 1;
        let mut depth = 1;
        let mut prev: Option<char> = None;
        while let Some(c) = self.peek(0) {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.i += 1;
                        return;
                    }
                }
                '"' | '\'' | '`' => {
                    self.skip_quoted();
                    prev = Some(c);
                    continue;
                }
                '/' if comments == Comments::Slash && self.peek(1) == Some('/') => {
                    self.skip_line();
                    prev = None;
                    continue;
                }
                '/' if comments == Comments::Slash && self.peek(1) == Some('*') => {
                    self.skip_block_comment();
                    prev = None;
                    continue;
                }
                '#' if comments == Comments::Hash
                    || (comments == Comments::HashAtWordStart && hash_starts_a_word(prev)) =>
                {
                    self.skip_line();
                    prev = None;
                    continue;
                }
                _ => {}
            }
            prev = Some(c);
            self.i += 1;
        }
    }
}

/// `#` starts a shell comment only where a word could start (the lexer's rule).
fn hash_starts_a_word(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => matches!(
            c,
            ' ' | '\t' | '\r' | '\n' | ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>'
        ),
    }
}

/// The innermost open call at byte `end`, with its active argument index.
fn open_call(text: &str, end: usize) -> Option<(String, u32)> {
    let mut stack: Vec<Open> = Vec::new();
    let mut s = Scan {
        cs: text[..end].char_indices().collect(),
        i: 0,
    };
    while let Some(c) = s.peek(0) {
        match c {
            // Crush strings; a backtick is not one outside a polyglot body.
            '"' | '\'' => {
                s.skip_quoted();
                continue;
            }
            '/' if s.peek(1) == Some('/') => {
                s.skip_line();
                continue;
            }
            '#' => {
                s.skip_line();
                continue;
            }
            '@' => {
                s.skip_at();
                continue;
            }
            '(' => {
                let at = s.cs[s.i].0;
                stack.push(match callee(text, at) {
                    Some(name) => Open::Call { name, commas: 0 },
                    None => Open::Paren,
                });
            }
            '[' => stack.push(Open::Paren),
            ')' | ']' => {
                if matches!(stack.last(), Some(Open::Call { .. } | Open::Paren)) {
                    stack.pop();
                }
            }
            '{' => stack.push(Open::Brace),
            '}' => {
                while let Some(top) = stack.pop() {
                    if matches!(top, Open::Brace) {
                        break;
                    }
                }
            }
            ';' => {
                while matches!(stack.last(), Some(Open::Call { .. } | Open::Paren)) {
                    stack.pop();
                }
            }
            ',' => {
                if let Some(Open::Call { commas, .. }) = stack.last_mut() {
                    *commas += 1;
                }
            }
            _ => {}
        }
        s.i += 1;
    }
    // Only the innermost entry counts: inside a grouping paren, a list or a
    // block there is no argument to help with.
    match stack.pop()? {
        Open::Call { name, commas } => Some((name, commas)),
        Open::Paren | Open::Brace => None,
    }
}

/// The parameters of a function this document defines: from crush-frontend's
/// parse, or as written in `fn name(...)` while the document does not parse.
fn user_params(content: &str, name: &str) -> Option<(bool, Vec<String>)> {
    if let Ok(program) = crush_frontend::parse_source(content) {
        let func = program.functions.get(name)?;
        let params = func
            .params
            .iter()
            .map(|(p, t)| match t.to_string().as_str() {
                "Any" => p.clone(),
                ty => format!("{p}: {ty}"),
            })
            .collect();
        return Some((func.is_async, params));
    }
    for raw in content.lines() {
        let line = raw.split("//").next().unwrap_or("");
        let words: Vec<&str> = line.split(|c: char| !is_ident(c)).collect();
        let is_def = words
            .windows(2)
            .any(|w| keywords::find(w[0]).is_some_and(|k| k.word == "fn") && w[1] == name);
        if !is_def {
            continue;
        }
        let open = line.find(&format!("{name}("))? + name.len() + 1;
        let close = open + line[open..].find(')')?;
        let params = line[open..close]
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect();
        return Some((false, params));
    }
    None
}

/// Builds `label(p1, p2) suffix` and the byte ranges of each parameter in it.
fn signature(
    prefix: &str,
    params: &[String],
    suffix: &str,
    doc: Option<String>,
) -> SignatureInformation {
    let mut label = format!("{prefix}(");
    let mut infos = Vec::with_capacity(params.len());
    for (n, p) in params.iter().enumerate() {
        if n > 0 {
            label.push_str(", ");
        }
        let start = label.encode_utf16().count() as u32;
        label.push_str(p);
        let end = label.encode_utf16().count() as u32;
        infos.push(ParameterInformation {
            label: ParameterLabel::LabelOffsets([start, end]),
            documentation: None,
        });
    }
    label.push(')');
    label.push_str(suffix);
    SignatureInformation {
        label,
        documentation: doc.map(|value| {
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            })
        }),
        parameters: Some(infos),
        active_parameter: None,
    }
}

/// Signature help at `pos`, or `None` when the cursor is not inside the
/// arguments of a capability or of a function this document defines.
pub fn signature_help(content: &str, pos: Position) -> Option<SignatureHelp> {
    let (name, commas) = open_call(content, offset_of(content, pos))?;
    let (info, count) = if let Some(cap) = catalog::find(&name) {
        let ret = if cap.returns { " -> value" } else { "" };
        match cap.argc {
            // Variadic: no parameter to highlight.
            None => (
                signature(&cap.name, &["...".into()], ret, Some(cap.markdown())),
                None,
            ),
            Some(n) => {
                let params: Vec<String> = (1..=n).map(|i| format!("arg{i}")).collect();
                (
                    signature(&cap.name, &params, ret, Some(cap.markdown())),
                    Some(n),
                )
            }
        }
    } else {
        let short = name.rsplit('.').next().unwrap_or(&name);
        if short != name {
            // A method on a value: nothing to say.
            return None;
        }
        let (is_async, params) = user_params(content, &name)?;
        let prefix = format!("{}fn {name}", if is_async { "async " } else { "" });
        let n = params.len();
        (signature(&prefix, &params, "", None), Some(n))
    };
    let active = count.filter(|n| (commas as usize) < *n).map(|_| commas);
    Some(SignatureHelp {
        signatures: vec![info],
        active_signature: Some(0),
        active_parameter: active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Signature help with the cursor at the `$0` in `src`.
    fn help_at(src: &str) -> Option<SignatureHelp> {
        let off = src.find("$0").expect("cursor");
        let content = src.replacen("$0", "", 1);
        let before = &content[..off];
        let line = before.matches('\n').count() as u32;
        let col = before
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .encode_utf16()
            .count() as u32;
        signature_help(
            &content,
            Position {
                line,
                character: col,
            },
        )
    }

    fn label(h: &SignatureHelp) -> &str {
        &h.signatures[0].label
    }

    #[test]
    fn a_capability_call_counts_its_arguments() {
        let h = help_at("let s = fs.read($0)").expect("help");
        assert_eq!(label(&h), "fs.read(arg1) -> value");
        assert_eq!(h.active_parameter, Some(0));
        let doc = format!("{:?}", h.signatures[0].documentation);
        assert!(doc.contains("--fs"), "{doc}");
    }

    #[test]
    fn the_second_argument_of_a_users_function() {
        let src = "fn area(w, h) {\n  return w * h\n}\nlet a = area(3, $0)\n";
        let h = help_at(src).expect("help");
        assert_eq!(label(&h), "fn area(w, h)");
        assert_eq!(h.active_parameter, Some(1));
        let ParameterLabel::LabelOffsets([s, e]) =
            h.signatures[0].parameters.as_ref().unwrap()[1].label
        else {
            panic!("offsets");
        };
        assert_eq!(&label(&h)[s as usize..e as usize], "h");
    }

    #[test]
    fn works_while_the_file_does_not_parse() {
        let h = help_at("fn area(w, h) {\n  return w * h\n}\nlet a = area(1, $0").expect("help");
        assert_eq!(label(&h), "fn area(w, h)");
        assert_eq!(h.active_parameter, Some(1));
    }

    #[test]
    fn commas_inside_strings_nested_calls_and_comments_do_not_count() {
        let src = "fn f(a, b, c) {\n}\nf(\"x,y\", g(1, 2), // a, b\n $0)";
        let h = help_at(src).expect("help");
        assert_eq!(h.active_parameter, Some(2));
    }

    #[test]
    fn the_innermost_call_wins_and_a_closed_call_is_gone() {
        let src = "fn f(a, b) {\n}\nf(1, fs.exists($0))";
        assert_eq!(label(&help_at(src).unwrap()), "fs.exists(arg1) -> value");
        assert!(help_at("let s = fs.read(\"a\")$0").is_none());
    }

    #[test]
    fn an_apostrophe_in_a_polyglot_comment_does_not_hide_later_calls() {
        // perseus's repro on #8: `# don't` used to open a string that never closed.
        let src = "@python {\n  # don't\n  x = 1\n}\nfs.read($0";
        assert_eq!(
            label(&help_at(src).expect("help")),
            "fs.read(arg1) -> value"
        );
        let src = "@js -> out {\n  // it's } fine\n  let s = `a ) b`; /* } */\n}\nfs.read($0";
        assert!(help_at(src).is_some(), "js comments and template strings");
        let src = "@bash[jq] {\n  echo $# \"}\"\n}\nfs.read($0";
        assert!(
            help_at(src).is_some(),
            "$# is not a comment, a quoted brace is not the end"
        );
    }

    #[test]
    fn inside_a_polyglot_body_nothing_and_annotations_are_not_bodies() {
        assert!(help_at("@python {\n  print($0").is_none());
        let src = "@errors(IoError)\nfn f(a, b) {\n}\nf(1, $0";
        assert_eq!(help_at(src).unwrap().active_parameter, Some(1));
    }

    #[test]
    fn crush_comments_and_quotes() {
        let src = "fn f(a, b) {\n}\nf(# it's, a comment\n 'x,y', $0";
        assert_eq!(help_at(src).unwrap().active_parameter, Some(1));
        // A backtick is not a Crush string, so it doesn't swallow the call.
        assert!(help_at("x ` y\nfs.read($0").is_some());
    }

    #[test]
    fn a_lambda_body_keeps_the_call_around_it() {
        let src = "fn each(xs, f, n) {\n}\neach([1, 2], |x| { let y = x; y }, $0";
        let h = help_at(src).expect("help");
        assert_eq!(h.active_parameter, Some(2));
        assert!(
            help_at("each(xs, |x| { let y = $0").is_none(),
            "inside the block"
        );
    }

    #[test]
    fn not_inside_a_call() {
        assert!(help_at("fn area(w, $0").is_none(), "a definition");
        assert!(help_at("if ($0").is_none(), "a keyword");
        assert!(help_at("let x = (1 + $0").is_none(), "grouping");
        assert!(help_at("let x = s.trim($0").is_none(), "a method");
        assert!(help_at("let x = nope($0").is_none(), "unknown");
        assert!(help_at("fs.read(1;\nlet y = $0").is_none(), "a `;` ends it");
    }

    #[test]
    fn too_many_arguments_highlight_nothing() {
        let h = help_at("fs.read(\"a\", $0").expect("help");
        assert_eq!(h.active_parameter, None);
    }
}
