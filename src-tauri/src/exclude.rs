//! Name-based exclusion rules applied during a scan.
//!
//! Each pattern is matched (case-insensitively) against an entry's *name* —
//! not its full path — so `node_modules` excludes that folder wherever it
//! appears, and `*.tmp` excludes temp files anywhere. Patterns support two glob
//! wildcards: `*` (any run of characters, incl. none) and `?` (one character).
//! Patterns without wildcards take a fast exact-match path.
//!
//! `matches()` is on the scan hot path (called once per directory entry, for
//! every entry on the volume), so the common exact-match case is written to
//! allocate nothing: `eq_ignore_ascii_case` compares in place and its built-in
//! length check rejects differently-sized names in O(1). Only the rarer glob
//! path allocates a lowercased buffer. Case-folding is ASCII, except that
//! exact patterns with a non-ASCII letter (`École`) are also compared with a
//! Unicode fold, for non-ASCII names only: exclusions protect folders from
//! deletion, and an ASCII fold would let `école` on disk slip past `École`.

/// A compiled set of exclusion patterns. Build once, query per directory entry.
#[derive(Default)]
pub struct Excluder {
    /// Patterns with no wildcards, kept in their original case and compared
    /// via `eq_ignore_ascii_case` (no per-query allocation).
    exact: Vec<String>,
    /// Exact patterns containing non-ASCII, as (lowercase, uppercase).
    exact_unicode: Vec<(String, String)>,
    /// Lowercased patterns containing `*`/`?`, as char vectors so glob matching
    /// never re-allocates the pattern per query.
    globs: Vec<Vec<char>>,
}

impl Excluder {
    /// Compile patterns. Blank/whitespace-only patterns are ignored.
    pub fn new(patterns: &[String]) -> Self {
        let mut exact = Vec::new();
        let mut exact_unicode = Vec::new();
        let mut globs = Vec::new();
        for p in patterns {
            let p = p.trim();
            if p.is_empty() {
                continue;
            }
            if p.contains('*') || p.contains('?') {
                globs.push(p.to_lowercase().chars().collect());
            } else {
                if !p.is_ascii() {
                    exact_unicode.push((p.to_lowercase(), p.to_uppercase()));
                }
                exact.push(p.to_string());
            }
        }
        Excluder { exact, exact_unicode, globs }
    }

    /// Does `name` match any pattern? Returns false cheaply for an empty matcher.
    pub fn matches(&self, name: &str) -> bool {
        // Exact patterns: allocation-free, length-prefiltered comparison.
        if self.exact.iter().any(|p| p.eq_ignore_ascii_case(name)) {
            return true;
        }
        // Equal if either the lowercase or the uppercase forms agree
        // (permissive: a false match only protects a folder).
        if !self.exact_unicode.is_empty() && !name.is_ascii() {
            let (lo, up) = (name.to_lowercase(), name.to_uppercase());
            if self.exact_unicode.iter().any(|(l, u)| *l == lo || *u == up) {
                return true;
            }
        }
        if self.globs.is_empty() {
            return false;
        }
        // Glob patterns are uncommon; allocate a lowercased buffer only here.
        let chars: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
        self.globs.iter().any(|g| glob_match(g, &chars))
    }
}

/// Classic `*`/`?` glob match with backtracking. Inputs are already lowercased.
fn glob_match(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    // Backtrack points for the most recent `*`.
    let (mut star_p, mut star_t): (Option<usize>, usize) = (None, 0);

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star_p = Some(p);
            star_t = t;
            p += 1;
        } else if let Some(sp) = star_p {
            // Mismatch: let the last `*` swallow one more character.
            p = sp + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    // Trailing `*`s in the pattern can match the empty remainder.
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(pats: &[&str]) -> Excluder {
        Excluder::new(&pats.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn non_ascii_exact_match_folds_case() {
        let e = ex(&["École", "Über"]);
        assert!(e.matches("école"));
        assert!(e.matches("ÉCOLE"));
        assert!(e.matches("über"));
        assert!(!e.matches("Ecole"));
        assert!(!e.matches("Übersicht"));
    }

    #[test]
    fn exact_match_is_case_insensitive() {
        let e = ex(&["node_modules", "$Recycle.Bin"]);
        assert!(e.matches("node_modules"));
        assert!(e.matches("NODE_MODULES"));
        assert!(e.matches("$RECYCLE.BIN"));
        assert!(!e.matches("node_modules2"));
    }

    #[test]
    fn star_wildcard() {
        let e = ex(&["*.tmp", "cache*"]);
        assert!(e.matches("foo.tmp"));
        assert!(e.matches("FOO.TMP"));
        assert!(e.matches(".tmp"));
        assert!(!e.matches("foo.tmpx"));
        assert!(e.matches("cache"));
        assert!(e.matches("cacheV2"));
    }

    #[test]
    fn question_wildcard_and_middle_star() {
        let e = ex(&["log?.txt", "a*z"]);
        assert!(e.matches("log1.txt"));
        assert!(!e.matches("log.txt")); // ? needs exactly one char
        assert!(!e.matches("log12.txt"));
        assert!(e.matches("az"));
        assert!(e.matches("a_middle_z"));
        assert!(!e.matches("a_middle_zz_no")); // must end in z
    }

    #[test]
    fn empty_excluder_matches_nothing() {
        let e = ex(&[]);
        assert!(!e.matches("anything"));
        // Blank/whitespace-only patterns are ignored, so this matches nothing too.
        let e2 = ex(&["  ", ""]);
        assert!(!e2.matches("anything"));
    }
}
