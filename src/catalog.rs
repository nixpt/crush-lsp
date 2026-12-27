//! The capability catalog: every capability a Crush host can register, with its
//! arity, its effects and the grant that unlocks it.
//!
//! `data/caps.json` is the output of `crush-run caps --json` (crush-lang-sdk's
//! `catalog()`), checked in so the server needs no runtime. Refresh it with
//! `scripts/update-caps.sh` when crush-ast adds or renames a capability.

use serde::Deserialize;
use std::sync::OnceLock;

/// One capability, as `crush-run caps --json` prints it.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Cap {
    pub name: String,
    /// `None` when the capability takes a variable number of arguments.
    pub argc: Option<usize>,
    pub returns: bool,
    pub effects: Vec<String>,
    /// `portable` (VM built-in), `always`, the stdlib, or the `crush run` flag
    /// that grants it (`--fs`, `--net`, ...).
    pub grant: String,
}

const CAPS_JSON: &str = include_str!("../data/caps.json");

/// Every capability in the snapshot, sorted by name.
pub fn caps() -> &'static [Cap] {
    static CAPS: OnceLock<Vec<Cap>> = OnceLock::new();
    CAPS.get_or_init(|| {
        let mut caps: Vec<Cap> = serde_json::from_str(CAPS_JSON)
            .expect("data/caps.json is the output of crush-run caps --json");
        caps.sort_by(|a, b| a.name.cmp(&b.name));
        caps
    })
}

/// The capability called `name` (`fs.read`, `len`), if there is one.
pub fn find(name: &str) -> Option<&'static Cap> {
    let caps = caps();
    caps.binary_search_by(|c| c.name.as_str().cmp(name))
        .ok()
        .map(|i| &caps[i])
}

/// The namespaces before the dot (`fs`, `io`, `str`, ...), sorted and unique.
pub fn namespaces() -> &'static [String] {
    static NS: OnceLock<Vec<String>> = OnceLock::new();
    NS.get_or_init(|| {
        let mut ns: Vec<String> = caps()
            .iter()
            .filter_map(|c| c.name.split_once('.').map(|(n, _)| n.to_string()))
            .collect();
        ns.sort();
        ns.dedup();
        ns
    })
}

/// The capabilities in namespace `ns` (`fs` gives `fs.read`, `fs.write`, ...).
pub fn in_namespace(ns: &str) -> impl Iterator<Item = &'static Cap> + '_ {
    caps()
        .iter()
        .filter(move |c| c.name.split_once('.').is_some_and(|(n, _)| n == ns))
}

impl Cap {
    /// Is it available without any grant from whoever runs the program?
    pub fn is_ambient(&self) -> bool {
        self.grant == "portable" || self.grant == "always" || self.grant.starts_with("stdlib")
    }

    /// `fs.read(1 argument) -> value`.
    pub fn signature(&self) -> String {
        let args = match self.argc {
            None => "...".to_string(),
            Some(1) => "1 argument".to_string(),
            Some(n) => format!("{n} arguments"),
        };
        let ret = if self.returns { " -> value" } else { "" };
        format!("{}({args}){ret}", self.name)
    }

    /// The hover text: signature, grant and effects.
    pub fn markdown(&self) -> String {
        let grant = if self.is_ambient() {
            format!("no grant needed ({})", self.grant)
        } else {
            format!("needs `{}`", self.grant)
        };
        let effects = if self.effects.is_empty() {
            "none".to_string()
        } else {
            self.effects
                .iter()
                .map(|e| format!("`{e}`"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!(
            "```crush\n{}\n```\nCapability: {grant}.  \nEffects: {effects}.",
            self.signature()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_parses_and_has_the_core_capabilities() {
        assert!(caps().len() > 100);
        let print = find("io.print").expect("io.print");
        assert!(print.is_ambient());
        let read = find("fs.read").expect("fs.read");
        assert!(read.grant.starts_with("--fs"), "{}", read.grant);
        assert!(!read.is_ambient());
        assert!(find("fs.no_such_thing").is_none());
    }

    #[test]
    fn namespaces_are_unique_and_list_their_members() {
        let ns = namespaces();
        assert!(ns.windows(2).all(|w| w[0] < w[1]));
        assert!(ns.iter().any(|n| n == "fs"));
        assert!(in_namespace("fs").all(|c| c.name.starts_with("fs.")));
        assert!(in_namespace("fs").any(|c| c.name == "fs.write"));
    }

    #[test]
    fn markdown_names_the_grant() {
        let md = find("fs.read").unwrap().markdown();
        assert!(md.contains("fs.read("), "{md}");
        assert!(md.contains("needs `--fs"), "{md}");
    }
}
