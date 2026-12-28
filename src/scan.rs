//! The parts of Crush source that are code, as crush-frontend's lexer sees
//! them: [`code_only`] blanks strings, comments and polyglot bodies so the
//! light scans (signature help, definitions) never read into them.

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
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
    /// and the language's own comments, and returns true. Otherwise moves
    /// past the `@name` and returns false.
    fn skip_at(&mut self) -> bool {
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
            return false;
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
        // `[deps]` and `-> outputs` may run over several lines: the lexer
        // skips all whitespace inside them, newlines included.
        if at(j) == Some('[') {
            while at(j).is_some_and(|c| !"]{}();\"'`".contains(c)) {
                j += 1;
            }
            if at(j) != Some(']') {
                self.i = after_name;
                return false;
            }
            j = skip_ws(j + 1);
        }
        if at(j) == Some('-') && at(j + 1) == Some('>') {
            j = skip_ws(j + 2);
            let name_or_list = |c: char| is_ident(c) || c == ',' || c.is_whitespace();
            if at(j) == Some('(') {
                j += 1;
                while at(j).is_some_and(name_or_list) {
                    j += 1;
                }
                if at(j) != Some(')') {
                    self.i = after_name;
                    return false;
                }
                j += 1;
            } else {
                while at(j).is_some_and(name_or_list) {
                    j += 1;
                }
            }
        }
        j = skip_ws(j);
        if at(j) != Some('{') {
            self.i = after_name;
            return false;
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
                        return true;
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
        // A body still open at the end of the text.
        true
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

/// `text` with every string, `//` or `#` comment and polyglot body
/// (`@python { ... }`, header included) replaced by spaces. Newlines stay,
/// and each blanked character keeps its byte length, so byte offsets and
/// lines in the result are the same as in `text`.
pub fn code_only(text: &str) -> String {
    let mut s = Scan {
        cs: text.char_indices().collect(),
        i: 0,
    };
    let n = s.cs.len();
    let mut out = String::with_capacity(text.len());
    let copy = |out: &mut String, cs: &[(usize, char)], from: usize, to: usize, blank: bool| {
        for &(_, c) in &cs[from.min(n)..to.min(n)] {
            if !blank || c == '\n' {
                out.push(c);
            } else {
                out.extend(std::iter::repeat_n(' ', c.len_utf8()));
            }
        }
    };
    while let Some(c) = s.peek(0) {
        let from = s.i;
        let blank = match c {
            // Crush strings; a backtick is not one outside a polyglot body.
            '"' | '\'' => {
                s.skip_quoted();
                true
            }
            '/' if s.peek(1) == Some('/') => {
                s.skip_line();
                true
            }
            '#' => {
                s.skip_line();
                true
            }
            '@' => s.skip_at(),
            _ => {
                s.i += 1;
                false
            }
        };
        copy(&mut out, &s.cs, from, s.i, blank);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::code_only;

    #[test]
    fn same_length_same_lines() {
        let src = "let s = \"名 // x\" # c\n@py {\n # it's\n}\nf(1)";
        let code = code_only(src);
        assert_eq!(code.len(), src.len());
        assert_eq!(code.lines().count(), src.lines().count());
        assert_eq!(code.lines().last(), Some("f(1)"));
        assert!(!code.contains('名') && !code.contains("it's") && !code.contains('@'));
        assert!(code.starts_with("let s = "));
    }

    #[test]
    fn annotations_and_malformed_headers_stay_code() {
        assert_eq!(code_only("@errors(Io)"), "@errors(Io)");
        assert_eq!(code_only("@js[a b] x"), "@js[a b] x");
    }

    #[test]
    fn a_header_over_several_lines_is_still_a_body() {
        // perseus's probes on #9.
        for src in [
            "@js[\n  npm:a\n] {\n  let s = `it's`;\n}\nX",
            "@js -> (\n a) {\n  let s = `it's`;\n}\nX",
            "@py -> a,\n b {\n # don't\n}\nX",
        ] {
            let code = code_only(src);
            assert!(code.trim() == "X", "{src:?} -> {code:?}");
        }
    }
}
