//! Prefilter: one Aho-Corasick automaton over the anchors of enabled rules
//! (arch §5). A file with no anchor skips extraction and analysis. Most
//! source files in big repos never mention git.

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};

/// Anchors until rules carry their own (arch §5, rule metadata `anchors`).
pub const DEFAULT_ANCHORS: &[&str] = &[
    "git",
    ".git/",
    "refs/",
    "{40",
    "\\{40",
    ",40}",
    ",40\\}",
    "4b825dc6",
    "e69de29b",
    "0000000000000000000000000000000000000000",
    "commentchar",
    "commentstring",
    "prefersymlinkrefs",
    "make",
    "meson",
];

pub struct Prefilter {
    ac: AhoCorasick,
}

impl Prefilter {
    pub fn new(anchors: &[&str]) -> Prefilter {
        let ac = AhoCorasickBuilder::new()
            .ascii_case_insensitive(true)
            .match_kind(MatchKind::LeftmostFirst)
            .build(anchors)
            .expect("anchors are small literals");
        Prefilter { ac }
    }

    /// Any anchor anywhere in `text`.
    pub fn hit(&self, text: &str) -> bool {
        self.ac.is_match(text)
    }
}

impl Default for Prefilter {
    fn default() -> Self {
        Prefilter::new(DEFAULT_ANCHORS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_insensitive_anchor_match() {
        let p = Prefilter::default();
        assert!(p.hit("subprocess.run(['GIT', 'init'])"));
        assert!(p.hit("[core]\n\tCommentChar = auto"));
        assert!(p.hit("re.compile(r'[0-9a-f]{40}')"));
        assert!(!p.hit("fn main() { println!(\"hello\"); }"));
    }
}
