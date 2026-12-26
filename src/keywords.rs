//! Crush's keywords, as crush-frontend's lexer reads them (`parser/lexer.rs`,
//! the keyword table in `read_identifier`), with the Nepali, Chinese and
//! Japanese aliases it accepts. `case` and `fallback` are not lexer keywords:
//! the parser reads them as contextual words inside a `match`.

/// One keyword: the English spelling, its aliases, and a one-line note.
pub struct Keyword {
    pub word: &'static str,
    pub aliases: &'static [&'static str],
    pub doc: &'static str,
}

pub const KEYWORDS: &[Keyword] = &[
    kw("let", &["manau", "设", "させ"], "Declares a variable: `let name = value`."),
    kw("mut", &[], "Marks a variable as mutable: `let mut name = value`."),
    kw("fn", &["karya", "函数", "関数"], "Defines a function: `fn name(params) { ... }`."),
    kw("if", &["yadi", "如果", "もし"], "Runs a block when a condition holds: `if cond { ... } else { ... }`."),
    kw("else", &["natra", "否则", "それ以外"], "The branch of an `if` taken when its condition fails."),
    kw("while", &["jaba_samma", "只要", "間"], "Repeats a block while a condition holds."),
    kw("for", &[], "Iterates: `for item in collection { ... }`."),
    kw("in", &[], "Separates the loop variable from the collection in a `for`."),
    kw("return", &["farkau", "返回", "戻る"], "Returns from the current function, with an optional value."),
    kw("try", &[], "Runs a block and hands any thrown error to its `catch`."),
    kw("catch", &[], "Handles the error thrown inside the preceding `try`."),
    kw("throw", &[], "Raises an error."),
    kw("break", &[], "Leaves the innermost loop."),
    kw("continue", &[], "Skips to the next iteration of the innermost loop."),
    kw("struct", &[], "Defines a structure: `struct Name { fields }`."),
    kw("use", &[], "Brings in a capability, MCP server or language: `use @mcp ...`, `use @cap ...`."),
    kw("import", &[], "Imports a module by name (`-` in a package name becomes `_`)."),
    kw("capability", &[], "`capability NAME PERMISSION`: parsed, not enforced yet. Grants come from whoever runs the program."),
    kw("async", &[], "Marks a function as asynchronous."),
    kw("await", &[], "Waits for an asynchronous value."),
    kw("spawn", &[], "Starts a function as a task: `spawn name(args)`."),
    kw("yield", &[], "Yields control: a bare `yield`."),
    kw("new", &[], "Builds a struct: `new Name { field: value }` (the same as `Name { ... }`) or `new Name(...)`."),
    kw("export", &[], "Exports a name to importers: `export name`."),
    kw("lang", &[], "Names a foreign language for a polyglot block."),
    kw("match", &[], "Matches a value against `case` arms, with an optional `fallback`."),
    kw("true", &["sahi", "真", "本当"], "The boolean true."),
    kw("false", &["galat", "假", "偽"], "The boolean false."),
    kw("null", &[], "The absent value."),
    kw("and", &[], "Logical and, the same as `&&`."),
    kw("or", &[], "Logical or, the same as `||`."),
    kw("not", &[], "Logical not, the same as `!`."),
];

const fn kw(word: &'static str, aliases: &'static [&'static str], doc: &'static str) -> Keyword {
    Keyword { word, aliases, doc }
}

/// The keyword spelled `word` in any of its languages.
pub fn find(word: &str) -> Option<&'static Keyword> {
    KEYWORDS
        .iter()
        .find(|k| k.word == word || k.aliases.contains(&word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_resolve_to_their_keyword() {
        assert_eq!(find("karya").unwrap().word, "fn");
        assert_eq!(find("设").unwrap().word, "let");
        assert_eq!(find("戻る").unwrap().word, "return");
        assert!(find("enum").is_none(), "Crush has no enum keyword");
    }

    #[test]
    fn every_spelling_is_unique() {
        let mut all: Vec<&str> = KEYWORDS
            .iter()
            .flat_map(|k| std::iter::once(k.word).chain(k.aliases.iter().copied()))
            .collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }
}
