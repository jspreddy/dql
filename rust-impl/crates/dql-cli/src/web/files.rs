//! Workspace tree of `.dql`, `.csv`, `.json`, markdown, and HTML files.
//! Paths cannot escape the root.
//!
//! The web UI can open all of them. Writes, and the MCP file tools, stay on `.dql`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::shape::Column;

/// One file at a time. Web saves compare the revision under this lock so two
/// windows cannot both pass the check and then overwrite each other.
static FILE_IO: Mutex<()> = Mutex::new(());

fn file_io() -> std::sync::MutexGuard<'static, ()> {
    FILE_IO.lock().unwrap_or_else(|err| err.into_inner())
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".venv",
    "venv",
    "node_modules",
    "target",
    "__pycache__",
    ".dynamodb-local",
    "dist",
    ".pytest_cache",
    "mockups",
];

/// A folder the file tree hides: a dot-folder (`.cursor`, `.claude`, `.git`, `.dqlrs-cache`) or
/// a build or tool folder in `SKIP_DIRS`. File routes and MCP file tools refuse paths through
/// them, so a credential in `.cursor/mcp.json` cannot be read or moved through dqlrs.
fn hidden_segment(part: &str) -> bool {
    part.starts_with('.') || SKIP_DIRS.contains(&part)
}

const HIDDEN_PATH: &str = "hidden and tool folders are not part of the workspace";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError(pub String);

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PathError {}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Node {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<Node>>,
}

pub fn resolve_inside(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    let raw = relative.trim().replace('\\', "/");
    if raw.starts_with('/') || raw.starts_with('~') {
        return Err(PathError("path must stay inside the workspace".to_string()));
    }
    let root = canonical_root(root)?;
    let mut candidate = root.clone();
    if !raw.is_empty() && raw != "." {
        for part in raw.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            if part == ".." {
                if candidate == root {
                    return Err(PathError("path must stay inside the workspace".to_string()));
                }
                candidate.pop();
                continue;
            }
            if hidden_segment(part) {
                return Err(PathError(HIDDEN_PATH.to_string()));
            }
            candidate.push(part);
        }
    }
    if candidate.exists() {
        let canon = candidate
            .canonicalize()
            .map_err(|err| PathError(err.to_string()))?;
        if canon != root && !canon.starts_with(&root) {
            return Err(PathError("path must stay inside the workspace".to_string()));
        }
        // A symlink inside the workspace must not lead into a hidden folder either.
        if let Ok(inside) = canon.strip_prefix(&root) {
            let hidden = inside
                .components()
                .any(|part| hidden_segment(&part.as_os_str().to_string_lossy()));
            if hidden {
                return Err(PathError(HIDDEN_PATH.to_string()));
            }
        }
        return Ok(canon);
    }
    if !candidate.starts_with(&root) {
        return Err(PathError("path must stay inside the workspace".to_string()));
    }
    Ok(candidate)
}

pub fn list_dql_files(root: &Path) -> Result<Vec<(String, String)>, PathError> {
    let node = tree(root)?;
    let mut files = Vec::new();
    collect_dql_files(&node, &mut files);
    files.sort();
    Ok(files)
}

fn collect_dql_files(node: &Node, files: &mut Vec<(String, String)>) {
    if node.kind == "file" && is_dql(Path::new(&node.path)) {
        files.push((node.path.clone(), node.name.clone()));
    }
    if let Some(children) = &node.children {
        for child in children {
            collect_dql_files(child, files);
        }
    }
}

pub fn tree(root: &Path) -> Result<Node, PathError> {
    fs::create_dir_all(root).map_err(|err| PathError(err.to_string()))?;
    let root = canonical_root(root)?;
    let (node, _hidden) = dir_node(&root, &root, true)?;
    node.ok_or_else(|| PathError("workspace is empty".to_string()))
}

pub fn make_dir(root: &Path, relative: &str) -> Result<String, PathError> {
    let path = dir_path(root, relative)?;
    if path.exists() {
        return Err(PathError(format!("{} already exists", display(relative))));
    }
    fs::create_dir_all(&path).map_err(|err| PathError(err.to_string()))?;
    rel(root, &path)
}

pub fn move_path(
    root: &Path,
    source: &str,
    dest: &str,
) -> Result<(String, &'static str), PathError> {
    let src = existing(root, source)?;
    let kind = if src.is_dir() { "dir" } else { "file" };
    let dst = if kind == "dir" {
        dir_path(root, dest)?
    } else {
        placed_file(root, dest)?
    };
    if dst == src {
        return Ok((rel(root, &src)?, kind));
    }
    if kind == "dir" && is_inside(&src, &dst) {
        return Err(PathError("cannot move a folder into itself".to_string()));
    }
    if dst.exists() {
        return Err(PathError(format!("{} already exists", rel(root, &dst)?)));
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|err| PathError(err.to_string()))?;
    }
    fs::rename(&src, &dst).map_err(|err| PathError(err.to_string()))?;
    Ok((rel(root, &dst)?, kind))
}

pub fn duplicate_path(root: &Path, source: &str) -> Result<(String, &'static str), PathError> {
    let src = existing(root, source)?;
    let kind = if src.is_dir() { "dir" } else { "file" };
    let dest = unique_copy(&src);
    if kind == "file" {
        fs::copy(&src, &dest).map_err(|err| PathError(err.to_string()))?;
    } else {
        copy_tree(&src, &dest)?;
    }
    Ok((rel(root, &dest)?, kind))
}

pub fn delete_path(root: &Path, relative: &str) -> Result<(), PathError> {
    let path = existing(root, relative)?;
    if path.is_file() {
        if !is_viewable(&path) {
            return Err(PathError(
                "only .dql, .csv, .json, .md, and .html files can be deleted".to_string(),
            ));
        }
        fs::remove_file(path).map_err(|err| PathError(err.to_string()))?;
        return Ok(());
    }
    if !directory_is_empty(&path)? {
        return Err(PathError(
            "Folder is not empty, so unable to delete it from here.".to_string(),
        ));
    }
    fs::remove_dir(path).map_err(|err| PathError(err.to_string()))?;
    Ok(())
}

pub fn read_text(root: &Path, relative: &str) -> Result<String, PathError> {
    let _guard = file_io();
    read_text_unlocked(root, relative)
}

fn read_text_unlocked(root: &Path, relative: &str) -> Result<String, PathError> {
    read_opened(root, relative, false)
}

/// Text of a `.dql`, `.csv`, or `.json` file for the web file view.
pub fn read_viewable(root: &Path, relative: &str) -> Result<String, PathError> {
    let _guard = file_io();
    read_opened(root, relative, true)
}

fn read_opened(root: &Path, relative: &str, viewable: bool) -> Result<String, PathError> {
    let path = resolve_inside(root, relative)?;
    if !path.is_file() {
        return Err(PathError(format!("{relative} is not a file")));
    }
    let allowed = if viewable {
        is_viewable(&path)
    } else {
        is_dql(&path)
    };
    if !allowed {
        let message = if viewable {
            "only .dql, .csv, .json, .md, and .html files can be opened"
        } else {
            "only .dql files can be opened"
        };
        return Err(PathError(message.to_string()));
    }
    fs::read_to_string(path).map_err(|err| PathError(err.to_string()))
}

/// MCP reads require a `.dql` path. Any other extension is rejected.
pub fn require_dql_read(relative: &str) -> Result<(), PathError> {
    if foreign_extension(relative) {
        return Err(PathError("only .dql files can be read".to_string()));
    }
    Ok(())
}

/// Editor saves and MCP create/update accept only `.dql` paths.
pub fn require_dql_change(relative: &str) -> Result<(), PathError> {
    if foreign_extension(relative) {
        return Err(PathError("only .dql files can be changed".to_string()));
    }
    Ok(())
}

struct LoadedTable {
    name: String,
    path: String,
    columns: Vec<Column>,
    items: Vec<Value>,
}

fn load_table_view(root: &Path, relative: &str) -> Result<LoadedTable, PathError> {
    if !is_tabular_name(relative) {
        return Err(PathError(
            "only .csv and .json files can be viewed as tables".to_string(),
        ));
    }
    let path = resolve_inside(root, relative)?;
    if !path.is_file() {
        return Err(PathError(format!("{relative} is not a file")));
    }
    let table = dql_engine::load_tabular_file(&path).map_err(PathError)?;
    let items = table
        .items
        .iter()
        .map(|item| {
            serde_json::from_str::<Value>(&dql_engine::json_util::item_to_json(item, 0))
                .unwrap_or(Value::Null)
        })
        .collect();
    let columns = table
        .columns
        .iter()
        .enumerate()
        .map(|(index, name)| Column {
            name: name.clone(),
            table: (index == 0).then(|| "hash".to_string()),
            index: None,
        })
        .collect();
    Ok(LoadedTable {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: rel(root, &path)?,
        columns,
        items,
    })
}

/// Every row of a `.csv` or `.json` file, for structure over the whole file.
pub fn tabular_all(
    root: &Path,
    relative: &str,
) -> Result<(String, Vec<Column>, Vec<Value>), PathError> {
    let loaded = load_table_view(root, relative)?;
    Ok((loaded.name, loaded.columns, loaded.items))
}

/// One page of a `.csv` or `.json` file, in the same shape as table rows.
pub fn tabular_page(
    root: &Path,
    relative: &str,
    page: usize,
    page_size: usize,
) -> Result<Value, PathError> {
    let loaded = load_table_view(root, relative)?;
    let page_size = page_size.max(1);
    let start = page.saturating_mul(page_size);
    let total = loaded.items.len();
    let end = (start + page_size).min(total);
    let items = if start >= total {
        Vec::new()
    } else {
        loaded.items[start..end].to_vec()
    };
    Ok(json!({
        "name": loaded.name,
        "path": loaded.path,
        "page": page,
        "page_size": page_size,
        "items": items,
        "columns": loaded.columns,
        "has_more": end < total,
    }))
}

pub fn is_missing(err: &PathError) -> bool {
    err.0.contains("is not a file")
}

/// SHA-256 of the file text. The web client sends this back as `base` on save.
/// Workspace-relative path for a filesystem event, or nothing when the path
/// is outside the root or in a directory the file tree hides.
pub fn relative_watch(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    if text.is_empty()
        || text.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || part.starts_with('.')
                || SKIP_DIRS.contains(&part)
        })
    {
        return None;
    }
    Some(text)
}

pub fn viewable_relative(relative: &str) -> bool {
    matches!(
        name_extension(relative).as_deref(),
        Some("dql" | "csv" | "json" | "md" | "markdown" | "html" | "htm")
    )
}

pub fn content_revision(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0xf) as usize] as char);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskFile {
    pub path: String,
    pub text: String,
    pub revision: String,
    pub missing: bool,
}

pub enum SaveFile {
    Stored(DiskFile),
    Conflict(DiskFile),
}

pub fn read_file(root: &Path, relative: &str) -> Result<DiskFile, PathError> {
    let text = read_viewable(root, relative)?;
    Ok(present(relative, &text))
}

/// Write `text` when `base` is the current revision.
///
/// `base == None` writes unconditionally, which is what MCP and older clients do.
/// A present `base` that does not match leaves the file untouched.
pub fn save_file(
    root: &Path,
    relative: &str,
    text: &str,
    base: Option<&str>,
) -> Result<SaveFile, PathError> {
    require_dql_change(relative)?;
    let _guard = file_io();
    match read_text_unlocked(root, relative) {
        Ok(current) => {
            if let Some(expected) = base {
                if content_revision(&current) != expected {
                    return Ok(SaveFile::Conflict(present(relative, &current)));
                }
            }
        }
        Err(err) if is_missing(&err) => {
            if base.is_some() {
                return Ok(SaveFile::Conflict(absent(relative)));
            }
        }
        Err(err) => return Err(err),
    }
    write_text_unlocked(root, relative, text)?;
    Ok(SaveFile::Stored(present(relative, text)))
}

fn present(relative: &str, text: &str) -> DiskFile {
    DiskFile {
        path: relative.to_string(),
        text: text.to_string(),
        revision: content_revision(text),
        missing: false,
    }
}

fn absent(relative: &str) -> DiskFile {
    DiskFile {
        path: relative.to_string(),
        text: String::new(),
        revision: "missing".to_string(),
        missing: true,
    }
}

pub fn normalized_dql(root: &Path, relative: &str) -> Result<String, PathError> {
    let path = dql_path(root, relative)?;
    let root = canonical_root(root)?;
    let relative = path
        .strip_prefix(&root)
        .map_err(|_| PathError("path must stay inside the workspace".to_string()))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

pub fn write_text(root: &Path, relative: &str, text: &str) -> Result<(), PathError> {
    require_dql_change(relative)?;
    let _guard = file_io();
    write_text_unlocked(root, relative, text)
}

fn write_text_unlocked(root: &Path, relative: &str, text: &str) -> Result<(), PathError> {
    let path = dql_path(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| PathError(err.to_string()))?;
    }
    fs::write(path, text).map_err(|err| PathError(err.to_string()))
}

pub fn create_file(root: &Path, relative: &str) -> Result<String, PathError> {
    let path = dql_path(root, relative)?;
    if path.exists() {
        return Err(PathError(format!("{relative} already exists")));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| PathError(err.to_string()))?;
    }
    fs::write(&path, "").map_err(|err| PathError(err.to_string()))?;
    rel(root, &path)
}

fn canonical_root(root: &Path) -> Result<PathBuf, PathError> {
    root.canonicalize()
        .map_err(|err| PathError(err.to_string()))
}

fn dql_path(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    let mut cleaned = relative.trim().replace('\\', "/");
    cleaned = cleaned.trim_start_matches('/').to_string();
    if cleaned.is_empty() || cleaned.ends_with('/') {
        return Err(PathError("choose a file name ending in .dql".to_string()));
    }
    require_dql_change(&cleaned)?;
    if !cleaned.to_ascii_lowercase().ends_with(".dql") {
        cleaned.push_str(".dql");
    }
    resolve_inside(root, &cleaned)
}

/// Destination for a move or rename. Tabular, markdown, and HTML names keep
/// their extension. Other names go through `dql_path`, which appends `.dql`.
fn placed_file(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    let cleaned = relative.trim().replace('\\', "/");
    let cleaned = cleaned.trim_start_matches('/').trim_end_matches('/');
    if cleaned.is_empty() {
        return Err(PathError("choose a file name".to_string()));
    }
    if keeps_extension(cleaned) {
        return resolve_inside(root, cleaned);
    }
    dql_path(root, cleaned)
}

fn dir_path(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    resolve_inside(root, &clean_relative(relative)?)
}

fn clean_relative(relative: &str) -> Result<String, PathError> {
    let cleaned = relative.trim().replace('\\', "/");
    let cleaned = cleaned.trim_matches('/');
    if cleaned.is_empty() {
        return Err(PathError("choose a name".to_string()));
    }
    if cleaned
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == ".." || part.starts_with('.'))
    {
        return Err(PathError("invalid name".to_string()));
    }
    Ok(cleaned.to_string())
}

fn dir_node(
    root: &Path,
    directory: &Path,
    is_root: bool,
) -> Result<(Option<Node>, bool), PathError> {
    let mut children = Vec::new();
    let mut hidden = false;
    let mut entries: Vec<_> = fs::read_dir(directory)
        .map_err(|err| PathError(err.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| PathError(err.to_string()))?;
    entries.sort_by(|left, right| {
        let left_dir = left.path().is_dir();
        let right_dir = right.path().is_dir();
        right_dir.cmp(&left_dir).then_with(|| {
            left.file_name()
                .to_string_lossy()
                .to_lowercase()
                .cmp(&right.file_name().to_string_lossy().to_lowercase())
        })
    });
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || (path.is_dir() && SKIP_DIRS.contains(&name.as_str())) {
            continue;
        }
        if path.is_dir() {
            let (node, child_hidden) = dir_node(root, &path, false)?;
            hidden |= child_hidden;
            if let Some(node) = node {
                children.push(node);
            }
            continue;
        }
        if path.is_file() && is_viewable(&path) {
            children.push(Node {
                kind: "file",
                name,
                path: rel(root, &path)?,
                children: None,
            });
        } else if path.is_file() {
            hidden = true;
        }
    }
    if children.is_empty() && hidden && !is_root {
        return Ok((None, true));
    }
    let path = rel(root, directory).unwrap_or_else(|_| ".".to_string());
    let name = if path == "." {
        root.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string())
    } else {
        directory
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    Ok((
        Some(Node {
            kind: "dir",
            name,
            path,
            children: Some(children),
        }),
        hidden,
    ))
}

fn existing(root: &Path, relative: &str) -> Result<PathBuf, PathError> {
    let root = canonical_root(root)?;
    let path = resolve_inside(&root, relative)?;
    if path == root || !path.exists() || !(path.is_file() || path.is_dir()) {
        return Err(PathError(
            "choose a file or folder in the workspace".to_string(),
        ));
    }
    Ok(path)
}

fn rel(root: &Path, path: &Path) -> Result<String, PathError> {
    let root = canonical_root(root)?;
    let path = if path.exists() {
        path.canonicalize()
            .map_err(|err| PathError(err.to_string()))?
    } else {
        path.to_path_buf()
    };
    if path == root {
        return Ok(".".to_string());
    }
    let relative = path
        .strip_prefix(&root)
        .map_err(|_| PathError("path must stay inside the workspace".to_string()))?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

fn display(relative: &str) -> String {
    let cleaned = relative.trim().replace('\\', "/");
    let cleaned = cleaned.trim_matches('/');
    if cleaned.is_empty() {
        "that path".to_string()
    } else {
        cleaned.to_string()
    }
}

fn is_inside(parent: &Path, child: &Path) -> bool {
    let parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    let child = if child.exists() {
        child.canonicalize().unwrap_or_else(|_| child.to_path_buf())
    } else {
        child.to_path_buf()
    };
    child == parent || child.starts_with(&parent)
}

fn unique_copy(src: &Path) -> PathBuf {
    let (stem, suffix) = if src.is_file() {
        (
            src.file_stem().and_then(|s| s.to_str()).unwrap_or("copy"),
            src.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| format!(".{ext}"))
                .unwrap_or_default(),
        )
    } else {
        (
            src.file_name().and_then(|s| s.to_str()).unwrap_or("copy"),
            String::new(),
        )
    };
    let parent = src.parent().unwrap_or(Path::new("."));
    let mut candidate = parent.join(format!("{stem} copy{suffix}"));
    let mut number = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{stem} copy {number}{suffix}"));
        number += 1;
    }
    candidate
}

fn copy_tree(src: &Path, dest: &Path) -> Result<(), PathError> {
    fs::create_dir_all(dest).map_err(|err| PathError(err.to_string()))?;
    for entry in fs::read_dir(src).map_err(|err| PathError(err.to_string()))? {
        let entry = entry.map_err(|err| PathError(err.to_string()))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || SKIP_DIRS.contains(&name_str.as_ref()) {
            continue;
        }
        let path = entry.path();
        let target = dest.join(&name);
        if path.is_dir() {
            copy_tree(&path, &target)?;
        } else if path.is_file() && is_viewable(&path) {
            fs::copy(path, target).map_err(|err| PathError(err.to_string()))?;
        }
    }
    Ok(())
}

fn directory_is_empty(path: &Path) -> Result<bool, PathError> {
    let mut entries = fs::read_dir(path).map_err(|err| PathError(err.to_string()))?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(err)) => Err(PathError(err.to_string())),
    }
}

fn is_dql(path: &Path) -> bool {
    extension(path) == "dql"
}

fn is_tabular_name(relative: &str) -> bool {
    matches!(name_extension(relative).as_deref(), Some("csv" | "json"))
}

fn keeps_extension(relative: &str) -> bool {
    matches!(
        name_extension(relative).as_deref(),
        Some("csv" | "json" | "md" | "markdown" | "html" | "htm")
    )
}

fn is_viewable(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "dql" | "csv" | "json" | "md" | "markdown" | "html" | "htm"
    )
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn name_extension(relative: &str) -> Option<String> {
    let name = relative.rsplit(['/', '\\']).next().unwrap_or(relative);
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn foreign_extension(relative: &str) -> bool {
    match name_extension(relative).as_deref() {
        Some("dql") | None => false,
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn tree_nests_dql_files_and_rejects_escape() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("queries")).unwrap();
        fs::write(root.path().join("queries/posts.dql"), "SCAN * FROM t;\n").unwrap();
        fs::create_dir(root.path().join("empty")).unwrap();
        fs::write(root.path().join("notes.txt"), "nope").unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::write(root.path().join("src/main.py"), "x").unwrap();
        let node = tree(root.path()).unwrap();
        let names: Vec<_> = node
            .children
            .unwrap()
            .iter()
            .map(|child| child.name.clone())
            .collect();
        assert_eq!(names, ["empty", "queries"]);
        let again = tree(root.path()).unwrap();
        let queries = again
            .children
            .unwrap()
            .into_iter()
            .find(|child| child.name == "queries")
            .unwrap();
        assert_eq!(queries.kind, "dir");
        assert_eq!(queries.children.unwrap()[0].path, "queries/posts.dql");
        assert!(resolve_inside(root.path(), "../secret.dql").is_err());
    }

    #[test]
    fn tree_shows_csv_and_json_for_the_web_view() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("users.csv"), "id,name\na,ada\n").unwrap();
        fs::write(root.path().join("cities.json"), "[{\"id\":\"a\"}]\n").unwrap();
        fs::write(root.path().join("notes.txt"), "hidden\n").unwrap();
        fs::create_dir(root.path().join("queries")).unwrap();
        fs::write(root.path().join("queries/posts.dql"), "SCAN * FROM t;\n").unwrap();
        let names: Vec<_> = tree(root.path())
            .unwrap()
            .children
            .unwrap()
            .into_iter()
            .map(|child| child.name)
            .collect();
        assert_eq!(names, ["queries", "cities.json", "users.csv"]);
        assert_eq!(
            read_file(root.path(), "users.csv").unwrap().text,
            "id,name\na,ada\n"
        );
        assert!(read_text(root.path(), "users.csv").is_err());
        assert!(read_text(root.path(), "cities.json").is_err());
        assert!(require_dql_read("users.csv").is_err());
        assert!(require_dql_read("cities.JSON").is_err());
        assert!(require_dql_read("notes.txt").is_err());
        assert!(require_dql_read("queries/posts.dql").is_ok());
        assert!(require_dql_read("queries/posts").is_ok());
        let listed = list_dql_files(root.path()).unwrap();
        assert_eq!(
            listed,
            [("queries/posts.dql".to_string(), "posts.dql".to_string())]
        );
        move_path(root.path(), "users.csv", "queries/users.csv").unwrap();
        assert!(root.path().join("queries/users.csv").is_file());
        assert!(!root.path().join("queries/users.csv.dql").exists());
        let original = fs::read(root.path().join("queries/users.csv")).unwrap();
        assert!(save_file(root.path(), "queries/users.csv", "changed\n", None).is_err());
        assert!(write_text(root.path(), "queries/users.csv", "changed\n").is_err());
        assert_eq!(
            fs::read(root.path().join("queries/users.csv")).unwrap(),
            original
        );
        let page = tabular_page(root.path(), "queries/users.csv", 0, 50).unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["name"], "ada");
        assert_eq!(page["has_more"], false);
        assert_eq!(page["columns"][0]["table"], "hash");
        let next = tabular_page(root.path(), "queries/users.csv", 1, 50).unwrap();
        assert!(next["items"].as_array().unwrap().is_empty());
        assert_eq!(next["has_more"], false);
        assert!(tabular_page(root.path(), "queries/posts.dql", 0, 50).is_err());
    }

    #[test]
    fn tree_shows_markdown_and_html_as_read_only_files() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("README.md"), "# Notes\n").unwrap();
        fs::write(root.path().join("guide.markdown"), "hello\n").unwrap();
        fs::write(root.path().join("diagram.html"), "<h1>Model</h1>\n").unwrap();
        fs::write(root.path().join("page.htm"), "<p>Page</p>\n").unwrap();
        fs::write(root.path().join("notes.txt"), "hidden\n").unwrap();
        fs::create_dir(root.path().join("queries")).unwrap();
        fs::write(root.path().join("queries/posts.dql"), "SCAN * FROM t;\n").unwrap();
        let names: Vec<_> = tree(root.path())
            .unwrap()
            .children
            .unwrap()
            .into_iter()
            .map(|child| child.name)
            .collect();
        assert_eq!(
            names,
            [
                "queries",
                "diagram.html",
                "guide.markdown",
                "page.htm",
                "README.md"
            ]
        );
        assert!(viewable_relative("README.md"));
        assert!(viewable_relative("Guide.MARKDOWN"));
        assert!(viewable_relative("nested/diagram.html"));
        assert!(viewable_relative("page.htm"));
        assert!(!viewable_relative("notes.txt"));
        assert_eq!(
            read_file(root.path(), "README.md").unwrap().text,
            "# Notes\n"
        );
        assert_eq!(
            read_file(root.path(), "diagram.html").unwrap().text,
            "<h1>Model</h1>\n"
        );
        assert!(read_text(root.path(), "README.md").is_err());
        assert!(read_text(root.path(), "diagram.html").is_err());
        assert!(save_file(root.path(), "README.md", "changed\n", None).is_err());
        assert!(write_text(root.path(), "diagram.html", "<p>x</p>").is_err());
        assert!(tabular_page(root.path(), "README.md", 0, 50).is_err());
        assert!(tabular_page(root.path(), "diagram.html", 0, 50).is_err());
        move_path(root.path(), "README.md", "queries/README.md").unwrap();
        assert!(root.path().join("queries/README.md").is_file());
        assert!(!root.path().join("queries/README.md.dql").exists());
        move_path(root.path(), "diagram.html", "queries/diagram.html").unwrap();
        assert!(root.path().join("queries/diagram.html").is_file());
    }

    #[test]
    fn move_duplicate_and_delete() {
        let root = tempfile::tempdir().unwrap();
        create_file(root.path(), "queries/posts.dql").unwrap();
        write_text(root.path(), "queries/posts.dql", "SCAN * FROM t;\n").unwrap();
        assert_eq!(make_dir(root.path(), "archive").unwrap(), "archive");
        let names: Vec<_> = tree(root.path())
            .unwrap()
            .children
            .unwrap()
            .into_iter()
            .map(|child| child.name)
            .collect();
        assert!(names.iter().any(|name| name == "archive"));
        assert_eq!(
            move_path(root.path(), "queries/posts.dql", "archive/posts.dql").unwrap(),
            ("archive/posts.dql".to_string(), "file")
        );
        assert_eq!(
            read_text(root.path(), "archive/posts.dql").unwrap(),
            "SCAN * FROM t;\n"
        );
        assert_eq!(
            duplicate_path(root.path(), "archive/posts.dql").unwrap(),
            ("archive/posts copy.dql".to_string(), "file")
        );
        assert_eq!(
            duplicate_path(root.path(), "archive/posts.dql").unwrap().0,
            "archive/posts copy 2.dql"
        );
        assert_eq!(
            duplicate_path(root.path(), "archive").unwrap(),
            ("archive copy".to_string(), "dir")
        );
        assert!(root.path().join("archive copy/posts.dql").is_file());
        assert!(move_path(root.path(), "archive", "archive/nested").is_err());
        assert!(move_path(root.path(), "archive/posts.dql", "../out.dql").is_err());
        fs::write(root.path().join("archive/notes.txt"), "keep").unwrap();
        assert_eq!(
            delete_path(root.path(), "archive").unwrap_err().0,
            "Folder is not empty, so unable to delete it from here."
        );
        fs::remove_file(root.path().join("archive/notes.txt")).unwrap();
        assert_eq!(
            delete_path(root.path(), "archive").unwrap_err().0,
            "Folder is not empty, so unable to delete it from here."
        );
        delete_path(root.path(), "archive/posts copy.dql").unwrap();
        assert!(!root.path().join("archive/posts copy.dql").exists());
        assert_eq!(
            delete_path(root.path(), "archive copy").unwrap_err().0,
            "Folder is not empty, so unable to delete it from here."
        );
        for name in ["posts.dql", "posts copy.dql", "posts copy 2.dql"] {
            delete_path(root.path(), &format!("archive copy/{name}")).unwrap();
        }
        delete_path(root.path(), "archive copy").unwrap();
        assert!(!root.path().join("archive copy").exists());
    }

    #[test]
    fn create_and_roundtrip() {
        let root = tempfile::tempdir().unwrap();
        let path = create_file(root.path(), "queries/new").unwrap();
        assert_eq!(path, "queries/new.dql");
        write_text(root.path(), &path, "ls;\n").unwrap();
        assert_eq!(read_text(root.path(), &path).unwrap(), "ls;\n");
    }

    #[test]
    fn save_file_keeps_a_newer_disk_copy() {
        let root = tempfile::tempdir().unwrap();
        let path = create_file(root.path(), "notes.dql").unwrap();
        let stored = save_file(root.path(), &path, "SELECT 1;\n", None).unwrap();
        let SaveFile::Stored(first) = stored else {
            panic!("first write should store");
        };
        write_text(root.path(), &path, "SELECT 2;\n").unwrap();
        let stale = save_file(root.path(), &path, "SELECT 3;\n", Some(&first.revision)).unwrap();
        let SaveFile::Conflict(current) = stale else {
            panic!("stale base should conflict");
        };
        assert_eq!(current.text, "SELECT 2;\n");
        assert!(!current.missing);
        assert_eq!(read_text(root.path(), &path).unwrap(), "SELECT 2;\n");
        let saved = save_file(root.path(), &path, "SELECT 3;\n", Some(&current.revision)).unwrap();
        let SaveFile::Stored(next) = saved else {
            panic!("current base should store");
        };
        assert_eq!(next.text, "SELECT 3;\n");
        assert_eq!(read_text(root.path(), &path).unwrap(), "SELECT 3;\n");

        fs::remove_file(root.path().join(&path)).unwrap();
        let gone = save_file(root.path(), &path, "SELECT 3;\n", Some(&next.revision)).unwrap();
        let SaveFile::Conflict(missing) = gone else {
            panic!("deleted file should conflict");
        };
        assert!(missing.missing);
        assert!(!root.path().join(&path).exists());
    }
}
