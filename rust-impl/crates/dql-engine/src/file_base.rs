//! Where SAVE, LOAD, and local-table file paths resolve.
//!
//! An absolute path is used as written. A path that starts with `./` is relative to the
//! folder of the `.dql` file being run. Any other relative path is relative to the
//! workspace, the folder dqlrs was started with. With no workspace set (the REPL,
//! `--command`, `--serve`), a relative path stays relative to the process directory.
//!
//! A [`FileBase::confined`] base (`dqlrs web`) keeps every path inside the workspace: no absolute
//! paths, no `..` above it, no hidden or tool folders, and no symlink out of it. An agent can
//! write a `.dql` file the person runs, so its `SAVE` and `LOAD` stay in the folder the person
//! opened. See `rust-docs/security/attacks/06-query-file-poisoning.md`.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileBase {
    workspace: Option<PathBuf>,
    script_dir: Option<PathBuf>,
    confined: bool,
}

/// Folders a confined path may not pass through, besides any name that starts with `.`.
const TOOL_DIRS: &[&str] = &[
    "venv",
    "node_modules",
    "target",
    "__pycache__",
    "dist",
    "mockups",
];

impl FileBase {
    /// `script_dir` is the folder of the `.dql` file being run. Without one, `./` paths use
    /// the workspace.
    pub fn new(workspace: Option<PathBuf>, script_dir: Option<PathBuf>) -> Self {
        Self {
            workspace,
            script_dir,
            confined: false,
        }
    }

    /// Like [`FileBase::new`], but every path must stay inside `workspace`.
    pub fn confined(workspace: PathBuf, script_dir: Option<PathBuf>) -> Self {
        Self {
            workspace: Some(workspace),
            script_dir,
            confined: true,
        }
    }

    /// Where `raw` points. A confined base refuses a path outside its workspace.
    pub fn resolve(&self, raw: &str) -> Result<PathBuf, String> {
        if !self.confined {
            return Ok(self.resolve_open(raw));
        }
        let Some(workspace) = &self.workspace else {
            return Ok(self.resolve_open(raw));
        };
        let raw = raw.trim_matches('"').trim_matches('\'');
        let refuse = || {
            Err(format!(
                "'{raw}' is outside the workspace; in dqlrs web, SAVE, LOAD, and local table files stay inside the folder dqlrs web opened (--dir), out of hidden and tool folders"
            ))
        };
        let path = Path::new(raw);
        if raw.starts_with('~') || path.has_root() || path.is_absolute() {
            return refuse();
        }
        // The folder the path starts from, relative to the workspace.
        let script_relative = raw.strip_prefix("./").or_else(|| raw.strip_prefix(".\\"));
        let start = match (script_relative, &self.script_dir) {
            (Some(_), Some(dir)) => match dir.strip_prefix(workspace) {
                Ok(inside) => inside.to_path_buf(),
                Err(_) => return refuse(),
            },
            _ => PathBuf::new(),
        };
        let rest = Path::new(script_relative.unwrap_or(raw));
        let mut parts: Vec<String> = start
            .components()
            .filter_map(|part| match part {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        for part in rest.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.pop().is_none() {
                        return refuse();
                    }
                }
                Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
                Component::RootDir | Component::Prefix(_) => return refuse(),
            }
        }
        if parts.is_empty()
            || parts
                .iter()
                .any(|part| part.starts_with('.') || TOOL_DIRS.contains(&part.as_str()))
        {
            return refuse();
        }
        let resolved = parts
            .iter()
            .fold(workspace.clone(), |dir, part| dir.join(part));
        // A symlink inside the workspace must not lead out of it.
        if let (Ok(root), Some(real)) = (workspace.canonicalize(), deepest_existing(&resolved)) {
            if !real.starts_with(&root) {
                return refuse();
            }
        }
        Ok(resolved)
    }

    fn resolve_open(&self, raw: &str) -> PathBuf {
        let raw = raw.trim_matches('"').trim_matches('\'');
        let path = Path::new(raw);
        if path.is_absolute() {
            return path.to_path_buf();
        }
        let script_relative = raw.strip_prefix("./").or_else(|| raw.strip_prefix(".\\"));
        if let Some(rest) = script_relative {
            if let Some(dir) = self.script_dir.as_ref().or(self.workspace.as_ref()) {
                return dir.join(rest);
            }
        }
        match &self.workspace {
            Some(workspace) => workspace.join(path),
            None => path.to_path_buf(),
        }
    }
}

/// The real path of `path`, or of its nearest ancestor that exists, with the rest appended.
fn deepest_existing(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(real) = current.canonicalize() {
            return Some(
                missing
                    .iter()
                    .rev()
                    .fold(real, |dir: PathBuf, part| dir.join(part)),
            );
        }
        missing.push(current.file_name()?.to_os_string());
        current = current.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "dql-file-base-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_confined_base_keeps_paths_in_the_workspace() {
        let root = TempDir::new();
        let workspace = root.0.join("ws");
        std::fs::create_dir_all(workspace.join("queries/daily")).unwrap();
        let base = FileBase::confined(workspace.clone(), Some(workspace.join("queries/daily")));
        assert_eq!(
            base.resolve("out.json").unwrap(),
            workspace.join("out.json")
        );
        assert_eq!(
            base.resolve("./in.csv").unwrap(),
            workspace.join("queries/daily/in.csv")
        );
        // `..` may climb from the file's folder, but not above the workspace.
        assert_eq!(
            base.resolve("./../shared.json").unwrap(),
            workspace.join("queries/shared.json")
        );
        for outside in [
            "/etc/passwd",
            "~/secret.json",
            "../sibling.json",
            "exports/../../sibling.json",
            "./../../../sibling.json",
            ".cursor/mcp.json",
            "data/.git/config",
            ".dqlrs-cache/x.json",
            "node_modules/x.json",
            "",
        ] {
            let err = base.resolve(outside).unwrap_err();
            assert!(err.contains("outside the workspace"), "{outside}: {err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_confined_base_refuses_a_symlink_out_of_the_workspace() {
        let root = TempDir::new();
        let workspace = root.0.join("ws");
        let elsewhere = root.0.join("elsewhere");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("secret.json"), "[]").unwrap();
        std::os::unix::fs::symlink(&elsewhere, workspace.join("link")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("secret.json"), workspace.join("s.json"))
            .unwrap();
        let base = FileBase::confined(workspace.clone(), None);
        assert!(base.resolve("link/secret.json").is_err());
        assert!(base.resolve("link/new.json").is_err());
        assert!(base.resolve("s.json").is_err());
        assert!(base.resolve("fresh/new.json").is_ok());
    }

    #[test]
    fn an_open_base_resolves_as_before() {
        let open = FileBase::new(Some(PathBuf::from("/work")), None);
        assert_eq!(
            open.resolve("/tmp/x.json").unwrap(),
            PathBuf::from("/tmp/x.json")
        );
        assert_eq!(
            open.resolve("../x.json").unwrap(),
            PathBuf::from("/work/../x.json")
        );
    }

    fn base() -> FileBase {
        FileBase::new(
            Some(PathBuf::from("/work")),
            Some(PathBuf::from("/work/queries/daily")),
        )
    }

    #[test]
    fn dot_slash_is_relative_to_the_dql_file() {
        assert_eq!(
            base().resolve_open("./out.json"),
            PathBuf::from("/work/queries/daily/out.json")
        );
        assert_eq!(
            base().resolve_open("'./data/in.csv'"),
            PathBuf::from("/work/queries/daily/data/in.csv")
        );
    }

    #[test]
    fn other_relative_paths_are_relative_to_the_workspace() {
        assert_eq!(
            base().resolve_open("out.json"),
            PathBuf::from("/work/out.json")
        );
        assert_eq!(
            base().resolve_open("exports/out.json"),
            PathBuf::from("/work/exports/out.json")
        );
        assert_eq!(
            base().resolve_open("../shared/out.json"),
            PathBuf::from("/work/../shared/out.json")
        );
    }

    #[test]
    fn absolute_paths_are_kept() {
        assert_eq!(
            base().resolve_open("/tmp/out.json"),
            PathBuf::from("/tmp/out.json")
        );
    }

    #[test]
    fn dot_slash_without_a_dql_file_uses_the_workspace() {
        let base = FileBase::new(Some(PathBuf::from("/work")), None);
        assert_eq!(
            base.resolve_open("./out.json"),
            PathBuf::from("/work/out.json")
        );
    }

    #[test]
    fn no_workspace_keeps_the_process_directory() {
        let base = FileBase::default();
        assert_eq!(base.resolve_open("./out.json"), PathBuf::from("./out.json"));
        assert_eq!(base.resolve_open("out.json"), PathBuf::from("out.json"));
    }
}
