//! Which folders are rebuildable: a folder name plus a marker file beside it.

pub enum Marker {
    /// Exact file name.
    Exact(&'static str),
    /// File name starting with this (e.g. `next.config.`).
    Prefix(&'static str),
    /// Any file with this extension (no dot), e.g. `py`.
    Ext(&'static str),
}

impl Marker {
    fn matches(&self, name: &str) -> bool {
        let l = name.to_ascii_lowercase();
        match self {
            Marker::Exact(m) => l == m.to_ascii_lowercase(),
            Marker::Prefix(p) => l.starts_with(&p.to_ascii_lowercase()),
            Marker::Ext(e) => l
                .rsplit_once('.')
                .is_some_and(|(stem, x)| !stem.is_empty() && x.eq_ignore_ascii_case(e)),
        }
    }
}

pub struct Rule {
    pub folder: &'static str,
    pub markers: &'static [Marker],
}

impl Rule {
    /// Does any sibling name (entries of the candidate's parent) satisfy a marker?
    pub fn marker_present<'a>(&self, sibling_names: impl IntoIterator<Item = &'a str>) -> bool {
        sibling_names
            .into_iter()
            .any(|n| self.markers.iter().any(|m| m.matches(n)))
    }
}

const GRADLE: &[Marker] = &[
    Marker::Exact("build.gradle"),
    Marker::Exact("build.gradle.kts"),
    Marker::Prefix("settings.gradle"),
];
const PYTHON_PROJECT: &[Marker] = &[
    Marker::Exact("pyproject.toml"),
    Marker::Exact("requirements.txt"),
    Marker::Exact("setup.py"),
];

pub const RULES: &[Rule] = &[
    Rule { folder: "node_modules", markers: &[Marker::Exact("package.json")] },
    Rule { folder: ".next", markers: &[Marker::Prefix("next.config.")] },
    Rule {
        folder: "dist",
        markers: &[
            Marker::Exact("package.json"),
            Marker::Prefix("vite.config."),
            Marker::Exact("tsconfig.json"),
        ],
    },
    Rule { folder: "target", markers: &[Marker::Exact("Cargo.toml")] },
    Rule { folder: "build", markers: GRADLE },
    Rule { folder: ".gradle", markers: GRADLE },
    Rule { folder: "__pycache__", markers: &[Marker::Ext("py")] },
    Rule { folder: ".venv", markers: PYTHON_PROJECT },
    Rule { folder: "venv", markers: PYTHON_PROJECT },
];

/// Folders the walker never enters, whether or not they are candidates.
const NEVER_DESCEND: &[&str] = &[
    "node_modules",
    "site-packages",
    ".venv",
    "venv",
    "vendor",
    ".git",
    "$recycle.bin",
    "system volume information",
];

/// A folder holding a `conda-meta` folder is a conda install or environment
/// (`anaconda3`, `envs\py311`): a tool install, not a project. Its
/// `Lib\...\__pycache__` folders belong to it, so the walker never goes in.
pub const CONDA_META: &str = "conda-meta";

/// Does a folder with these subfolder names belong to a tool install?
pub fn is_tool_install<'a>(subfolder_names: impl IntoIterator<Item = &'a str>) -> bool {
    subfolder_names.into_iter().any(|n| n.eq_ignore_ascii_case(CONDA_META))
}

pub fn rule_for(name: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.folder.eq_ignore_ascii_case(name))
}

/// Renamed copies of a dependency folder (`node_modules.heal-backup`,
/// `node_modules.orphaned-park-...`) left behind by package managers and
/// repair tools: as much a dependency tree as the original.
const NEVER_DESCEND_PREFIX: &str = "node_modules.";

pub fn never_descend(name: &str) -> bool {
    NEVER_DESCEND.iter().any(|n| n.eq_ignore_ascii_case(name))
        || name
            .get(..NEVER_DESCEND_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(NEVER_DESCEND_PREFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_modules_needs_package_json() {
        let r = rule_for("node_modules").unwrap();
        assert!(r.marker_present(["package.json", "src"]));
        assert!(!r.marker_present(["src", "readme.md"]));
    }

    #[test]
    fn names_and_markers_are_case_insensitive() {
        let r = rule_for("Node_Modules").unwrap();
        assert!(r.marker_present(["PACKAGE.JSON"]));
    }

    #[test]
    fn prefix_and_extension_markers() {
        assert!(rule_for(".next").unwrap().marker_present(["next.config.mjs"]));
        assert!(rule_for("dist").unwrap().marker_present(["vite.config.ts"]));
        assert!(rule_for("build").unwrap().marker_present(["settings.gradle.kts"]));
        assert!(rule_for("__pycache__").unwrap().marker_present(["app.py"]));
        assert!(rule_for("__pycache__").unwrap().marker_present(["APP.PY"]));
        assert!(Marker::Ext("PY").matches("app.py"));
        assert!(!rule_for("__pycache__").unwrap().marker_present([".py", "py"]));
    }

    #[test]
    fn unknown_folder_has_no_rule() {
        assert!(rule_for("src").is_none());
        assert!(rule_for("builds").is_none());
    }

    #[test]
    fn never_descend_list() {
        assert!(never_descend("node_modules"));
        assert!(never_descend("Site-Packages"));
        assert!(never_descend("$RECYCLE.BIN"));
        assert!(!never_descend("src"));
    }

    #[test]
    fn renamed_node_modules_copies_are_never_descended_or_candidates() {
        for n in ["node_modules.heal-backup", "NODE_MODULES.orphaned-park-41504-x", "node_modules."] {
            assert!(never_descend(n), "{n}");
            assert!(rule_for(n).is_none(), "{n}");
        }
        assert!(!never_descend("node_modules_old"));
        assert!(!never_descend("my.node_modules.bak"));
    }
}
