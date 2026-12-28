//! Completion and hover as pure functions of a document's text and an LSP
//! position, so they can be tested without a client.
//!
//! Everything they offer comes from Crush itself: the capability catalog
//! (`crush-run caps --json`), the lexer's keyword table, and the names the
//! document defines.

use crate::{catalog, keywords};
use tower_lsp::lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, MarkupContent, MarkupKind, Position, Range,
};

/// The byte offset in `line` of LSP column `character`, which counts UTF-16
/// code units. Clamped to the line's end.
pub fn byte_col(line: &str, character: u32) -> usize {
    let mut units = 0u32;
    for (i, ch) in line.char_indices() {
        if units >= character {
            return i;
        }
        units += ch.len_utf16() as u32;
    }
    line.len()
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn line_at(content: &str, line: u32) -> &str {
    content.lines().nth(line as usize).unwrap_or("")
}

/// The start of the dotted word (`fs.re`) that ends at byte `col`.
fn word_start(line: &str, col: usize) -> usize {
    line[..col]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c) || *c == '.')
        .last()
        .map_or(col, |(i, _)| i)
}

/// The end of the dotted word that contains byte `col`.
fn word_end(line: &str, col: usize) -> usize {
    line[col..]
        .char_indices()
        .find(|(_, c)| !(is_ident(*c) || *c == '.'))
        .map_or(line.len(), |(i, _)| col + i)
}

/// One definition in the document: where its name is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub kind: CompletionItemKind,
    /// The name's range, in LSP (UTF-16) positions.
    pub range: Range,
}

/// Every `fn`, `struct` and `let` (skipping `mut`) in the document, in order,
/// with where its name is written. A light scan rather than a parse, so it
/// still works while the file is half-typed; `//` and `#` comments are
/// skipped, and keyword aliases count (`karya`, `函数`).
pub fn definitions(content: &str) -> Vec<Definition> {
    let mut out = Vec::new();
    for (n, raw) in content.lines().enumerate() {
        let code_end = [raw.find("//"), raw.find('#')]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(raw.len());
        let line = &raw[..code_end];
        // Words with their byte offsets.
        let mut words: Vec<(usize, &str)> = Vec::new();
        let mut start = None;
        for (i, c) in line.char_indices().chain([(line.len(), ' ')]) {
            match (is_ident(c), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    words.push((s, &line[s..i]));
                    start = None;
                }
                _ => {}
            }
        }
        for (i, (_, w)) in words.iter().enumerate() {
            let kind = match keywords::find(w).map(|k| k.word) {
                Some("fn") => CompletionItemKind::FUNCTION,
                Some("struct") => CompletionItemKind::STRUCT,
                Some("let") => CompletionItemKind::VARIABLE,
                _ => continue,
            };
            let mut j = i + 1;
            if words.get(j).map(|w| w.1) == Some("mut") {
                j += 1;
            }
            let Some(&(at, name)) = words.get(j) else {
                continue;
            };
            if keywords::find(name).is_some() || name.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            let col = |b: usize| line[..b].encode_utf16().count() as u32;
            out.push(Definition {
                name: name.to_string(),
                kind,
                range: Range {
                    start: Position {
                        line: n as u32,
                        character: col(at),
                    },
                    end: Position {
                        line: n as u32,
                        character: col(at + name.len()),
                    },
                },
            });
        }
    }
    out
}

/// A name the document defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSymbol {
    pub name: String,
    pub kind: CompletionItemKind,
}

/// The functions, structs and variables the document defines, each once.
pub fn document_symbols(content: &str) -> Vec<DocSymbol> {
    let mut out: Vec<DocSymbol> = Vec::new();
    for d in definitions(content) {
        if !out.iter().any(|s| s.name == d.name) {
            out.push(DocSymbol {
                name: d.name,
                kind: d.kind,
            });
        }
    }
    out
}

/// Where the name under the cursor is defined in this document. A `let`
/// that is shadowed resolves to the nearest definition at or above the
/// cursor; otherwise the first one (a function called above its `fn`).
/// `None` on a member (`x.y`), a capability, or a name defined nowhere.
pub fn definition(content: &str, pos: Position) -> Option<Range> {
    let line = line_at(content, pos.line);
    let col = byte_col(line, pos.character);
    let (start, end) = (word_start(line, col), word_end(line, col));
    let word = &line[start..end];
    if word.is_empty() || word.contains('.') {
        return None;
    }
    let defs: Vec<Definition> = definitions(content)
        .into_iter()
        .filter(|d| d.name == word)
        .collect();
    defs.iter()
        .rev()
        .find(|d| d.range.start.line <= pos.line)
        .or_else(|| defs.first())
        .map(|d| d.range)
}

fn markdown(value: String) -> Documentation {
    Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value,
    })
}

fn cap_item(label: &str, cap: &catalog::Cap) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(CompletionItemKind::FUNCTION),
        detail: Some(cap.signature()),
        documentation: Some(markdown(cap.markdown())),
        ..Default::default()
    }
}

/// The completions at `pos`. After `ns.` (a capability namespace such as
/// `fs.`) only that namespace's capabilities; after any other `x.` nothing,
/// since the server does not know the members of user values; otherwise the
/// keywords, the bare capabilities, the namespaces and the document's names.
pub fn completions(content: &str, pos: Position) -> Vec<CompletionItem> {
    let line = line_at(content, pos.line);
    let col = byte_col(line, pos.character);
    let word = &line[word_start(line, col)..col];

    if let Some((ns, _)) = word.rsplit_once('.') {
        return catalog::in_namespace(ns)
            .map(|cap| cap_item(&cap.name[ns.len() + 1..], cap))
            .collect();
    }

    let mut items: Vec<CompletionItem> = Vec::new();
    for sym in document_symbols(content) {
        items.push(CompletionItem {
            label: sym.name,
            kind: Some(sym.kind),
            detail: Some("defined in this file".to_string()),
            ..Default::default()
        });
    }
    for kw in keywords::KEYWORDS {
        items.push(CompletionItem {
            label: kw.word.to_string(),
            kind: Some(CompletionItemKind::KEYWORD),
            detail: Some(kw.doc.to_string()),
            ..Default::default()
        });
    }
    for ns in catalog::namespaces() {
        let n = catalog::in_namespace(ns).count();
        items.push(CompletionItem {
            label: ns.clone(),
            kind: Some(CompletionItemKind::MODULE),
            detail: Some(format!("{n} capabilities")),
            ..Default::default()
        });
    }
    for cap in catalog::caps().iter().filter(|c| !c.name.contains('.')) {
        items.push(cap_item(&cap.name, cap));
    }
    let mut seen = std::collections::HashSet::new();
    items.retain(|i| seen.insert(i.label.clone()));
    items
}

/// `fn name(a, b)` as written in the source: the fallback while the document
/// does not parse, which is most of the time it is being typed.
fn written_signature(content: &str, name: &str) -> Option<String> {
    for raw in content.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        let words: Vec<&str> = line.split(|c: char| !is_ident(c)).collect();
        let is_def = words
            .windows(2)
            .any(|w| keywords::find(w[0]).is_some_and(|k| k.word == "fn") && w[1] == name);
        if !is_def {
            continue;
        }
        let close = line.find(')')?;
        return Some(format!("```crush\n{}\n```", &line[..=close]));
    }
    None
}

/// `fn name(a, b: Int)`, from crush-frontend's parse of the whole document,
/// or as written when the document does not parse.
fn function_signature(content: &str, name: &str) -> Option<String> {
    let Ok(program) = crush_frontend::parse_source(content) else {
        return written_signature(content, name);
    };
    let func = program.functions.get(name)?;
    let params: Vec<String> = func
        .params
        .iter()
        .map(|(p, t)| match t.to_string().as_str() {
            "Any" => p.clone(),
            ty => format!("{p}: {ty}"),
        })
        .collect();
    let asyncness = if func.is_async { "async " } else { "" };
    let mut md = format!("```crush\n{asyncness}fn {name}({})\n```", params.join(", "));
    if let Some(a) = &func.annotations {
        for (label, list) in [
            ("errors", &a.errors),
            ("reads", &a.reads),
            ("writes", &a.writes),
        ] {
            if !list.is_empty() {
                md.push_str(&format!("  \n`@{label}` {}", list.join(", ")));
            }
        }
    }
    Some(md)
}

/// The hover text at `pos`, or `None` when the word under the cursor is not a
/// capability, a namespace, a keyword or a function this document defines.
pub fn hover(content: &str, pos: Position) -> Option<String> {
    let line = line_at(content, pos.line);
    let col = byte_col(line, pos.character);
    let (start, end) = (word_start(line, col), word_end(line, col));
    let word = &line[start..end];
    if word.is_empty() {
        return None;
    }
    // The dotted name up to the end of the segment under the cursor:
    // `fs` when hovering `fs` in `fs.read`, `fs.read` when hovering `read`.
    let seg_end = word[col - start..]
        .find('.')
        .map_or(word.len(), |i| col - start + i);
    let upto = word[..seg_end].trim_start_matches('.');
    let segment = upto.rsplit('.').next().unwrap_or(upto);

    if let Some(cap) = catalog::find(upto) {
        return Some(cap.markdown());
    }
    if !upto.contains('.') && catalog::namespaces().iter().any(|n| n == upto) {
        let caps: Vec<&catalog::Cap> = catalog::in_namespace(upto).collect();
        let mut grants: Vec<&str> = caps.iter().map(|c| c.grant.as_str()).collect();
        grants.sort();
        grants.dedup();
        return Some(format!(
            "`{upto}`: {} capabilities. Grant: {}.",
            caps.len(),
            grants.join(", ")
        ));
    }
    if upto.contains('.') {
        // A member of something that is not a capability namespace.
        return None;
    }
    if let Some(kw) = keywords::find(segment) {
        let aliases = if kw.aliases.is_empty() {
            String::new()
        } else {
            format!(" (also {})", kw.aliases.join(", "))
        };
        return Some(format!("`{}`{aliases}: {}", kw.word, kw.doc));
    }
    function_signature(content, segment)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn byte_col_counts_utf16_units() {
        assert_eq!(byte_col("abc", 2), 2);
        assert_eq!(byte_col("设 y", 1), "设".len());
        assert_eq!(byte_col("😀x", 2), "😀".len());
        assert_eq!(byte_col("ab", 99), 2);
    }

    #[test]
    fn after_a_namespace_dot_only_its_capabilities() {
        let items = completions("let s = fs.\n", at(0, 11));
        let l = labels(&items);
        assert!(l.contains(&"read") && l.contains(&"write"), "{l:?}");
        assert!(!l.contains(&"let"));
        assert!(items
            .iter()
            .all(|i| i.detail.as_deref().unwrap().starts_with("fs.")));
    }

    #[test]
    fn after_a_user_value_dot_nothing() {
        assert!(completions("let p = point.\n", at(0, 14)).is_empty());
    }

    #[test]
    fn plain_completions_hold_keywords_namespaces_and_the_files_names() {
        let src = "fn area(w, h) { return w * h }\nstruct Box { w }\nlet mut total = 0\n\n";
        let items = completions(src, at(3, 0));
        let l = labels(&items);
        for want in ["area", "Box", "total", "let", "match", "fs", "io"] {
            assert!(l.contains(&want), "missing {want}: {l:?}");
        }
        assert!(!l.contains(&"enum"), "Crush has no enum keyword");
    }

    #[test]
    fn a_cursor_mid_character_does_not_panic() {
        // 😀 is two UTF-16 units, so column 1 falls inside it.
        let _ = completions("设\n", at(0, 1));
        let _ = hover("😀\n", at(0, 1));
    }

    #[test]
    fn hover_on_a_capability_names_its_grant() {
        let src = "let t = fs.read(\"a\")\n";
        let md = hover(src, at(0, 12)).expect("hover on read");
        assert!(md.contains("fs.read(") && md.contains("--fs"), "{md}");
        let ns = hover(src, at(0, 9)).expect("hover on fs");
        assert!(ns.starts_with("`fs`:"), "{ns}");
    }

    #[test]
    fn hover_on_a_keyword_and_an_alias() {
        assert!(hover("let x = 1\n", at(0, 1)).unwrap().starts_with("`let`"));
        assert!(hover("karya f() { }\n", at(0, 2))
            .unwrap()
            .starts_with("`fn`"));
    }

    #[test]
    fn hover_on_a_users_function_shows_its_signature() {
        let src = "fn area(w, h) {\n    return w * h\n}\nlet a = area(2, 3)\n";
        let md = hover(src, at(3, 9)).expect("hover on area");
        assert!(md.contains("fn area(w, h)"), "{md}");
    }

    #[test]
    fn hover_on_a_function_still_works_while_the_file_does_not_parse() {
        let src = "fn area(w, h) {\n    return w * h\n}\nlet x = fs.\n";
        assert!(crush_frontend::parse_source(src).is_err());
        let md = hover(src, at(0, 4)).expect("hover on area");
        assert!(md.contains("fn area(w, h)"), "{md}");
    }

    #[test]
    fn hover_on_nothing_known_is_none() {
        assert!(hover("let zzz = 1\n", at(0, 5)).is_none());
        assert!(hover("let p = point.x\n", at(0, 14)).is_none());
        assert!(hover("\n", at(0, 0)).is_none());
    }

    #[test]
    fn document_symbols_skip_comments_and_keywords() {
        let s = document_symbols("// fn ghost()\nfn real() {}\nlet mut n = 1\nlet 2\n");
        let names: Vec<&str> = s.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["real", "n"]);
    }

    #[test]
    fn definitions_carry_utf16_ranges() {
        let d = definitions("let 名 = 1\nfn 😀f(a) {}\n  struct P {}");
        let got: Vec<(&str, u32, u32, u32)> = d
            .iter()
            .map(|d| {
                (
                    d.name.as_str(),
                    d.range.start.line,
                    d.range.start.character,
                    d.range.end.character,
                )
            })
            .collect();
        // 😀 is not an identifier character, so `fn 😀f` defines `f`, two
        // UTF-16 units (one char) after `fn `.
        assert_eq!(got, [("名", 0, 4, 5), ("f", 1, 5, 6), ("P", 2, 9, 10)]);
    }

    #[test]
    fn go_to_a_function_defined_below_its_call() {
        let src = "let a = area(2, 3)\nfn area(w, h) {\n  return w * h\n}\n";
        let r = definition(src, at(0, 9)).expect("area");
        assert_eq!(
            (r.start.line, r.start.character, r.end.character),
            (1, 3, 7)
        );
    }

    #[test]
    fn a_shadowed_let_goes_to_the_nearest_one_above() {
        let src = "let x = 1\nprint(x)\nlet x = 2\nprint(x)\n";
        assert_eq!(definition(src, at(1, 6)).unwrap().start.line, 0);
        assert_eq!(definition(src, at(3, 6)).unwrap().start.line, 2);
    }

    #[test]
    fn aliases_and_mut_count_and_comments_do_not() {
        let src = "karya f() {}\nlet mut n = 0 # let ghost = 1\nf()\nn\nghost\n";
        assert_eq!(definition(src, at(2, 0)).unwrap().start.line, 0);
        assert_eq!(definition(src, at(3, 0)).unwrap().start.character, 8);
        assert!(definition(src, at(4, 1)).is_none());
    }

    #[test]
    fn no_definition_for_members_capabilities_or_blanks() {
        let src = "let read = 1\nfs.read(\"a\")\n\n";
        assert!(
            definition(src, at(1, 4)).is_none(),
            "fs.read is a capability"
        );
        assert!(definition(src, at(2, 0)).is_none());
    }
}
