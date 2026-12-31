//! MCP tools for Cursor and Claude.
//!
//! `dqlrs --mcp` speaks newline-delimited JSON-RPC on stdio. `dqlrs web --mcp`
//! serves the same tools at `/mcp` on the web host, using that process's session
//! and workspace. Logs stay off stdout.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::meta::ls::web_table_list;
use crate::session::Session;
use crate::web::files::{self, PathError};
use crate::web::search::search;

const PROTOCOL_VERSION: &str = "2024-11-05";
const SERVER_NAME: &str = "dqlrs";

struct ToolError {
    message: String,
}

impl ToolError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

pub struct McpServer {
    session: Session,
    root: PathBuf,
    initialized: bool,
}

impl McpServer {
    pub fn new(session: Session, root: PathBuf) -> Self {
        Self {
            session,
            root,
            initialized: false,
        }
    }

    /// Handle one JSON-RPC message. Notifications return `None`.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        exchange(&mut self.initialized, &mut self.session, &self.root, line)
    }
}

/// Handle one JSON-RPC message against a shared session and workspace.
///
/// Notifications return `None`. The web server uses this so `/mcp` and `/api`
/// share one connection.
pub fn exchange(
    initialized: &mut bool,
    session: &mut Session,
    root: &Path,
    line: &str,
) -> Option<String> {
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            return Some(rpc_error(Value::Null, -32700, "parse error"));
        }
    };
    let id = message.get("id").cloned()?;
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = dispatch(initialized, session, root, method, &params);
    Some(match result {
        Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}).to_string(),
        Err((code, message)) => rpc_error(id, code, &message),
    })
}

fn dispatch(
    initialized: &mut bool,
    session: &mut Session,
    root: &Path,
    method: &str,
    params: &Value,
) -> Result<Value, (i32, String)> {
    if method != "initialize" && method != "ping" && !*initialized {
        return Err((-32002, "server not initialized".to_string()));
    }
    match method {
        "initialize" => Ok(initialize(initialized, root, params)),
        "ping" => Ok(json!({})),
        "logging/setLevel" => Ok(json!({})),
        "resources/list" => Ok(json!({"resources": []})),
        "prompts/list" => Ok(json!({"prompts": []})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => call_tool(session, root, params),
        _ => Err((-32601, format!("unknown method {method}"))),
    }
}

fn initialize(initialized: &mut bool, root: &Path, params: &Value) -> Value {
    *initialized = true;
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .filter(|version| !version.is_empty())
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": SERVER_NAME,
            "title": "dqlrs",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "DynamoDB Query Language: search tables and .dql files, lint queries, and read only the temp tables the user grants.",
        },
        "instructions": mcp_instructions(root),
    })
}

fn mcp_instructions(root: &Path) -> String {
    let workspace = absolute_dir(root);
    let workspace = workspace.display();
    format!(
        "The dqlrs workspace is {workspace}, the same folder dqlrs web uses. If that directory is locally in scope of the Cursor or Claude workspace, prefer local file edits for .dql files. If it is not in scope, prefer the MCP tools create_query_file, read_query_file, and update_query_file to create and edit .dql files. Call help before writing DQL you are unsure of. Omit topic for the command list, or pass a topic such as select. global_search finds table names, cached columns and indexes, and queries in files. lint_query checks a script, and lint_query_file checks a workspace .dql file, for parse errors and for queries the engine would reject, without running them or fetching a missing definition. list_tables and describe_tables use the shared table cache for this connection. list_granted_tables and read_granted_table read only temp tables the user granted with GRANT MCP READ ON TEMPTABLE in dqlrs web. You cannot run a query, grant a table, or read anything that was not granted. To ask for rows, call request_access with one SELECT or SCAN. The user runs that query and decides whether to grant the result. request_access works only on dqlrs web --mcp."
    )
}

fn call_tool(session: &mut Session, root: &Path, params: &Value) -> Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "tools/call requires a name".to_string()))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match name {
        "help" => tool_value(help_tool(&arguments)),
        "global_search" => tool_value(global_search(session, root, &arguments)),
        "lint_query" => tool_value(lint_query(session, root, &arguments)),
        "lint_query_file" => tool_value(lint_query_file(session, root, &arguments)),
        "list_tables" => tool_value(list_tables(session, &arguments)),
        "describe_tables" => tool_value(describe_tables(session, &arguments)),
        "list_granted_tables" => tool_value(list_granted_tables(session)),
        "request_access" => tool_value(Err(ToolError::new(
            "request_access is only available on dqlrs web --mcp",
        ))),
        "read_granted_table" => tool_value(read_granted_table(session, &arguments)),
        "list_query_files" => tool_value(list_query_files(root)),
        "create_query_file" => tool_value(create_query_file(root, &arguments)),
        "read_query_file" => tool_value(read_query_file(root, &arguments)),
        "update_query_file" => tool_value(update_query_file(root, &arguments)),
        _ => Err((-32602, format!("unknown tool {name}"))),
    }
}

fn help_tool(arguments: &Value) -> Result<Value, ToolError> {
    let topic = match arguments.get("topic") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let topic = text.trim().trim_end_matches(';').trim();
            if topic.is_empty() {
                None
            } else {
                Some(topic)
            }
        }
        Some(_) => return Err(ToolError::new("topic must be a string")),
    };
    let page = dql_engine::help_page(topic).map_err(ToolError::new)?;
    let mut value = page.to_value();
    value["text"] = json!(page.plain());
    Ok(value)
}

fn lint_query(session: &mut Session, root: &Path, arguments: &Value) -> Result<Value, ToolError> {
    let text = match arguments.get("text").and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None if arguments.get("path").is_none() => {
            return Err(ToolError::new("Pass query text or query file path."));
        }
        None => read_query_text(root, arguments)?,
    };
    lint_report(session, &text)
}

fn lint_query_file(
    session: &mut Session,
    root: &Path,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let text = read_query_text(root, arguments)?;
    lint_report(session, &text)
}

fn read_query_text(root: &Path, arguments: &Value) -> Result<String, ToolError> {
    let path = required_str(arguments, "path")?;
    let path = dql_read_path(root, path)?;
    files::read_text(root, &path).map_err(path_error)
}

fn dql_read_path(root: &Path, path: &str) -> Result<String, ToolError> {
    files::require_dql_read(path).map_err(path_error)?;
    files::normalized_dql(root, path).map_err(path_error)
}

fn lint_report(session: &mut Session, text: &str) -> Result<Value, ToolError> {
    let report = crate::web::lint::lint_script(session, text);
    serde_json::to_value(report).map_err(|err| ToolError::new(err.to_string()))
}

fn global_search(
    session: &mut Session,
    root: &Path,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let query = required_str(arguments, "query")?;
    let results = search(session, root, query);
    serde_json::to_value(results).map_err(|err| ToolError::new(err.to_string()))
}

fn list_tables(session: &mut Session, arguments: &Value) -> Result<Value, ToolError> {
    let pattern = optional_str(arguments, "pattern").unwrap_or("");
    let refresh = optional_bool(arguments, "refresh");
    let listed = web_table_list(session, pattern, refresh, false).map_err(ToolError::new)?;
    serde_json::to_value(listed).map_err(|err| ToolError::new(err.to_string()))
}

fn describe_tables(session: &mut Session, arguments: &Value) -> Result<Value, ToolError> {
    let tables = table_names(arguments)?;
    if tables.is_empty() {
        return Err(ToolError::new("name at least one table"));
    }
    let refresh = optional_bool(arguments, "refresh");
    let mut described = Vec::new();
    for name in tables {
        described.push(describe_one(session, &name, refresh));
    }
    Ok(json!({ "tables": described }))
}

fn describe_one(session: &mut Session, name: &str, refresh: bool) -> Value {
    match session.engine.describe(name, refresh) {
        Ok(Some(meta)) => {
            let from_cache = session.engine.last_read_from_cache();
            let indexes = meta
                .local_indexes
                .values()
                .map(|index| {
                    json!({
                        "name": index.name,
                        "kind": "local",
                        "hashKey": index.hash_key,
                        "rangeKey": index.range_key,
                    })
                })
                .chain(meta.global_indexes.values().map(|index| {
                    json!({
                        "name": index.name,
                        "kind": "global",
                        "hashKey": index.hash_key.name,
                        "rangeKey": index.range_key.as_ref().map(|field| field.name.clone()),
                    })
                }))
                .collect::<Vec<_>>();
            let mut described = json!({
                "name": meta.name,
                "schema": meta.schema_dql(),
                "hashKey": meta.hash_key,
                "rangeKey": meta.range_key,
                "attributes": meta.attrs.keys().cloned().collect::<Vec<_>>(),
                "indexes": indexes,
                "status": status_name(meta.status),
                "fromCache": from_cache,
            });
            if session.engine.temp_table_granted(&meta.name) {
                described["granted"] = json!(true);
            }
            described
        }
        Ok(None) => json!({ "name": name, "error": format!("table {name} not found") }),
        Err(err) => json!({ "name": name, "error": err.to_string() }),
    }
}

fn list_granted_tables(session: &mut Session) -> Result<Value, ToolError> {
    let tables = session
        .engine
        .granted_tables()
        .into_iter()
        .map(|grant| {
            json!({
                "name": grant.name,
                "rows": grant.rows,
                "columns": grant.columns.into_iter().map(|column| {
                    let mut value = json!({
                        "name": column.name,
                        "type": column.data_type,
                    });
                    if let Some(key) = column.key {
                        value["key"] = json!(key);
                    }
                    value
                }).collect::<Vec<_>>(),
                "granted_at": grant.granted_at,
                "query": grant.query,
            })
        })
        .collect::<Vec<_>>();
    if tables.is_empty() {
        Ok(json!({
            "tables": [],
            "hint": "Nothing is granted. Ask the user to run CREATE TEMPTABLE … AS (SELECT …) and GRANT MCP READ ON TEMPTABLE name in dqlrs web."
        }))
    } else {
        Ok(json!({ "tables": tables }))
    }
}

fn read_granted_table(session: &mut Session, arguments: &Value) -> Result<Value, ToolError> {
    let table = required_str(arguments, "table")?;
    let limit = optional_limit(arguments)?;
    let offset = optional_offset(arguments)?;
    let attributes = optional_attributes(arguments)?;
    let page = session
        .engine
        .read_granted_table(table, limit, offset, attributes.as_deref())
        .map_err(|err| ToolError::new(err.to_string()))?;
    let rows = page
        .rows
        .iter()
        .map(dql_engine::json_util::item_to_json_value)
        .collect::<Vec<_>>();
    Ok(json!({
        "table": table,
        "rows": rows,
        "total": page.total,
        "offset": page.offset,
        "next_offset": page.next_offset,
    }))
}

fn optional_limit(arguments: &Value) -> Result<usize, ToolError> {
    match arguments.get("limit") {
        None | Some(Value::Null) => Ok(100),
        Some(Value::Number(number)) => usize_arg(number, "limit"),
        Some(_) => Err(ToolError::new("limit must be from 1 to 1000")),
    }
}

fn optional_offset(arguments: &Value) -> Result<usize, ToolError> {
    match arguments.get("offset") {
        None | Some(Value::Null) => Ok(0),
        Some(Value::Number(number)) => usize_arg(number, "offset"),
        Some(_) => Err(ToolError::new("offset must be a non-negative integer")),
    }
}

fn usize_arg(number: &serde_json::Number, name: &str) -> Result<usize, ToolError> {
    let value = number
        .as_u64()
        .ok_or_else(|| ToolError::new(format!("{name} must be a non-negative integer")))?;
    usize::try_from(value).map_err(|_| ToolError::new(format!("{name} is out of range")))
}

fn optional_attributes(arguments: &Value) -> Result<Option<Vec<String>>, ToolError> {
    match arguments.get("attributes") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => {
            let mut names = Vec::new();
            for value in values {
                let Some(name) = value.as_str() else {
                    return Err(ToolError::new("attributes must be a list of strings"));
                };
                names.push(name.to_string());
            }
            Ok(Some(names))
        }
        Some(_) => Err(ToolError::new("attributes must be a list of strings")),
    }
}

fn list_query_files(root: &Path) -> Result<Value, ToolError> {
    let files = files::list_dql_files(root).map_err(path_error)?;
    let files = files
        .into_iter()
        .map(|(path, name)| json!({"path": path, "name": name}))
        .collect::<Vec<_>>();
    Ok(json!({ "files": files }))
}

fn create_query_file(root: &Path, arguments: &Value) -> Result<Value, ToolError> {
    let path = required_str(arguments, "path")?;
    files::require_dql_change(path).map_err(path_error)?;
    let text = optional_str(arguments, "text").unwrap_or("");
    let created = files::create_file(root, path).map_err(path_error)?;
    if !text.is_empty() {
        files::write_text(root, &created, text).map_err(path_error)?;
    }
    Ok(json!({ "path": created, "text": text }))
}

fn read_query_file(root: &Path, arguments: &Value) -> Result<Value, ToolError> {
    let path = required_str(arguments, "path")?;
    let path = dql_read_path(root, path)?;
    let text = files::read_text(root, &path).map_err(path_error)?;
    Ok(json!({ "path": path, "text": text }))
}

fn update_query_file(root: &Path, arguments: &Value) -> Result<Value, ToolError> {
    let path = required_str(arguments, "path")?;
    files::require_dql_change(path).map_err(path_error)?;
    let text = required_str(arguments, "text")?;
    let path = files::normalized_dql(root, path).map_err(path_error)?;
    if files::read_text(root, &path).is_err() {
        return Err(ToolError::new(format!("{path} does not exist")));
    }
    files::write_text(root, &path, text).map_err(path_error)?;
    Ok(json!({ "path": path, "text": text }))
}

/// The text after the MCP label when `dqlrs web` starts with `/mcp` off.
/// The header pill turns it on; `--mcp` only chooses the starting state.
pub fn web_mcp_off_detail(url: &str) -> String {
    format!("off. The MCP pill turns it on at {url}")
}

/// One line for `dqlrs web` when `/mcp` starts off.
pub fn web_mcp_hint(listen: &str) -> String {
    format!(
        "MCP        {}",
        web_mcp_off_detail(&format!("http://{listen}/mcp"))
    )
}

/// Cursor and Claude snippets for the HTTP MCP endpoint.
pub fn http_client_config(url: &str, token: &str) -> String {
    let (cursor, claude) = http_client_snippets(url, token);
    format!("Cursor (.cursor/mcp.json):\n{cursor}\n\nClaude (.mcp.json):\n{claude}")
}

/// The `mcpServers` JSON for Cursor (`.cursor/mcp.json`) and Claude (`.mcp.json`), in that
/// order, for an HTTP `/mcp` at `url` with the bearer `token`.
pub fn http_client_snippets(url: &str, token: &str) -> (String, String) {
    let headers = json!({ "Authorization": format!("Bearer {token}") });
    let cursor = pretty_servers(json!({ "url": url, "headers": headers.clone() }));
    let claude = pretty_servers(json!({ "type": "http", "url": url, "headers": headers }));
    (cursor, claude)
}

/// Cursor and Claude snippet for a stdio `dqlrs --mcp` process.
pub fn stdio_client_config(
    command: &str,
    dir: &Path,
    region: &str,
    endpoint: Option<(&str, u16)>,
    memory: bool,
) -> String {
    let mut args = vec![
        "--mcp".to_string(),
        "--dir".to_string(),
        absolute_dir(dir).display().to_string(),
        "-r".to_string(),
        region.to_string(),
    ];
    if let Some((host, port)) = endpoint {
        args.extend([
            "-H".to_string(),
            host.to_string(),
            "-p".to_string(),
            port.to_string(),
        ]);
    }
    let mut entry = json!({
        "command": command,
        "args": args,
    });
    if memory && endpoint.is_none() {
        entry["env"] = json!({ "DQL_BACKEND": "memory" });
    }
    format!(
        "Cursor (.cursor/mcp.json) and Claude (.mcp.json or claude_desktop_config.json):\n{}",
        pretty_servers(entry)
    )
}

fn pretty_servers(entry: Value) -> String {
    serde_json::to_string_pretty(&json!({ "mcpServers": { "dqlrs": entry } }))
        .unwrap_or_else(|_| "{}".to_string())
}

fn absolute_dir(dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        return dir.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(dir))
        .unwrap_or_else(|_| dir.to_path_buf())
}

pub fn run(session: Session, root: PathBuf) -> std::io::Result<()> {
    let command = std::env::current_exe()
        .ok()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "dqlrs".to_string());
    let endpoint = session.local_endpoint.clone();
    let config = stdio_client_config(
        &command,
        &root,
        &session.region,
        endpoint.as_ref().map(|(host, port)| (host.as_str(), *port)),
        session.engine.is_memory(),
    );
    eprintln!("{}", crate::style::Style::stderr().config(&config));
    let mut server = McpServer::new(session, root);
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = server.handle_line(&line) {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn tool_value(result: Result<Value, ToolError>) -> Result<Value, (i32, String)> {
    match result {
        Ok(value) => Ok(tool_content(value, false)),
        Err(err) => Ok(tool_content(json!({"error": err.message.clone()}), true)),
    }
}

pub fn tool_ok(value: Value) -> Value {
    tool_content(value, false)
}

pub fn tool_err(message: impl Into<String>) -> Value {
    tool_content(json!({ "error": message.into() }), true)
}

/// A tool result. A success carries the value twice: as text, and as `structuredContent`
/// matching the tool's `outputSchema`. An error is text only, `{"error": …}`, with
/// `isError: true`; some clients check any `structuredContent` against `outputSchema`, which
/// describes success.
fn tool_content(value: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    if is_error {
        return json!({
            "content": [{ "type": "text", "text": text }],
            "isError": true,
        });
    }
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": value,
        "isError": false,
    })
}

fn rpc_error(id: Value, code: i32, message: &str) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
    .to_string()
}

fn required_str<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    match arguments.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() || key == "text" => Ok(text),
        Some(Value::String(_)) => Err(ToolError::new(format!("{key} is empty"))),
        Some(_) => Err(ToolError::new(format!("{key} must be a string"))),
        None => Err(ToolError::new(format!("missing {key}"))),
    }
}

fn optional_str<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str)
}

fn optional_bool(arguments: &Value, key: &str) -> bool {
    arguments.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn table_names(arguments: &Value) -> Result<Vec<String>, ToolError> {
    if let Some(name) = arguments.get("table").and_then(Value::as_str) {
        if !name.trim().is_empty() {
            return Ok(vec![name.to_string()]);
        }
    }
    match arguments.get("tables") {
        Some(Value::String(name)) if !name.trim().is_empty() => Ok(vec![name.clone()]),
        Some(Value::Array(items)) => {
            let mut names = Vec::new();
            for item in items {
                let Some(name) = item.as_str() else {
                    return Err(ToolError::new("tables must be strings"));
                };
                if !name.trim().is_empty() {
                    names.push(name.to_string());
                }
            }
            Ok(names)
        }
        Some(_) => Err(ToolError::new(
            "tables must be a string or a list of strings",
        )),
        None => Err(ToolError::new("missing tables")),
    }
}

fn path_error(err: PathError) -> ToolError {
    ToolError::new(err.0)
}

fn status_name(status: dql_models::TableStatus) -> &'static str {
    match status {
        dql_models::TableStatus::Active => "ACTIVE",
        dql_models::TableStatus::Creating => "CREATING",
        dql_models::TableStatus::Updating => "UPDATING",
        dql_models::TableStatus::Deleting => "DELETING",
    }
}

fn tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "help",
            "DQL help",
            read(false),
            help_output(),
            "Show DQL help. Omit topic for the command list. Pass a topic such as select, scan, insert, create, or opt for syntax and examples.",
            json!({
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "description": "Command name, such as select. Omit for the full list." }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "global_search",
            "Search tables and queries",
            read(false),
            search_output(),
            "Search table names, cached columns and indexes, and queries in .dql files.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to match" }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        ),
        tool(
            "lint_query",
            "Lint a DQL script",
            read(false),
            lint_output(),
            "Check a DQL script for parse errors and, when a table definition is known, for queries the engine would reject. Does not run the query or fetch missing definitions. ok is false when there is an error. Warnings mean a table has no cached definition.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "DQL script to check" },
                    "path": { "type": "string", "description": "Workspace .dql file to check when text is omitted" }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "lint_query_file",
            "Lint a .dql file",
            read(false),
            lint_output(),
            "Check a workspace .dql file for parse errors and, when a table definition is known, for queries the engine would reject. Does not run the file or fetch missing definitions. ok is false when there is an error. Warnings mean a table has no cached definition.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Workspace .dql file to check" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        tool(
            "request_access",
            "Ask the user for rows",
            ask(),
            access_output(),
            "Ask the user to run one SELECT or SCAN and decide whether to grant the result. Pass query for a new request, or request with an id to wait on one already made. Returns pending, granted, or denied. This works only on dqlrs web --mcp.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "One SELECT or SCAN. Omit when waiting on request." },
                    "request": { "type": "string", "description": "Id returned with a pending request." }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "list_granted_tables",
            "List granted temp tables",
            read(false),
            granted_list_output(),
            "List temp tables the user granted with GRANT MCP READ ON TEMPTABLE. Returns nothing else. You cannot grant a table yourself.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ),
        tool(
            "read_granted_table",
            "Read a granted temp table",
            read(false),
            granted_rows_output(),
            "Read rows from one temp table the user granted. Reads the in-memory copy only, never DynamoDB. limit is 1 to 1000 and defaults to 100. attributes keeps only those names.",
            json!({
                "type": "object",
                "properties": {
                    "table": { "type": "string", "description": "Granted temp table name" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Rows to return. Default 100." },
                    "offset": { "type": "integer", "minimum": 0, "description": "Rows to skip. Default 0." },
                    "attributes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Attribute names to keep. Omit for every attribute."
                    }
                },
                "required": ["table"],
                "additionalProperties": false
            }),
        ),
        tool(
            "list_tables",
            "List tables",
            read(true),
            table_list_output(),
            "List table names. Uses the saved list, and fetches it when none is saved. Does not describe every table. A granted temp table has granted set to true. To read rows, use read_granted_table.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Optional glob or ls-style match" },
                    "refresh": { "type": "boolean", "description": "Reload the saved list from the database" }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "describe_tables",
            "Describe tables",
            read(true),
            describe_output(),
            "Describe one or more tables. Uses a cached definition when one is saved. refresh=true asks the database again. A granted temp table has granted set to true. This does not return rows.",
            json!({
                "type": "object",
                "properties": {
                    "tables": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Table names"
                    },
                    "table": { "type": "string", "description": "One table name" },
                    "refresh": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
        ),
        tool(
            "list_query_files",
            "List .dql files",
            read(false),
            file_list_output(),
            "List .dql files in the workspace directory.",
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        ),
        tool(
            "create_query_file",
            "Create a .dql file",
            create(),
            file_output(),
            "Create a new .dql file. Fails if the path already exists.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Workspace-relative path, such as queries/orders.dql" },
                    "text": { "type": "string", "description": "File contents" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        tool(
            "read_query_file",
            "Read a .dql file",
            read(false),
            file_output(),
            "Read a .dql file from the workspace.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        ),
        tool(
            "update_query_file",
            "Replace a .dql file",
            replace(),
            file_output(),
            "Replace the contents of an existing .dql file.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "text": { "type": "string" }
                },
                "required": ["path", "text"],
                "additionalProperties": false
            }),
        ),
    ]
}

/// One tool for `tools/list`: its name, a title for people, what it does, the hints clients
/// use to decide whether to ask before calling it, and the shape of its arguments and result.
/// Errors come back as text only, with `isError: true` (see [`tool_content`]).
fn tool(
    name: &str,
    title: &str,
    annotations: Value,
    output: Value,
    description: &str,
    schema: Value,
) -> Value {
    let mut annotations = annotations;
    annotations["title"] = json!(title);
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": schema,
        "outputSchema": output,
        "annotations": annotations,
    })
}

/// Reads only. `open_world` when it may ask DynamoDB.
fn read(open_world: bool) -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": open_world,
    })
}

/// Opens a request for the user to decide; changes no data.
fn ask() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// Writes a new file; never overwrites one.
fn create() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// Overwrites an existing file. The same text twice leaves the same file.
fn replace() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": true,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn array_of(items: Value) -> Value {
    json!({ "type": "array", "items": items })
}

fn help_output() -> Value {
    let block = object(
        json!({
            "kind": { "type": "string", "description": "heading, prose, code, or entry" },
            "text": { "type": "string" },
            "name": { "type": "string" },
            "summary": { "type": "string" }
        }),
        &["kind"],
    );
    object(
        json!({
            "topic": { "type": "string" },
            "title": { "type": "string" },
            "blocks": array_of(block),
            "text": { "type": "string", "description": "The whole page as plain text" }
        }),
        &["topic", "title", "blocks", "text"],
    )
}

fn search_output() -> Value {
    let hit = object(
        json!({
            "kind": { "type": "string", "description": "table, column, index, or query" },
            "title": { "type": "string" },
            "detail": { "type": "string" },
            "table": { "type": "string" },
            "path": { "type": "string", "description": "Workspace .dql file, for a query" },
            "offset": { "type": "integer", "description": "Character offset in path" }
        }),
        &["kind", "title", "detail"],
    );
    object(json!({ "items": array_of(hit) }), &["items"])
}

fn lint_output() -> Value {
    let issue = object(
        json!({
            "severity": { "type": "string", "enum": ["error", "warning"] },
            "message": { "type": "string" },
            "offset": { "type": "integer" },
            "end": { "type": "integer" },
            "line": { "type": "integer" },
            "column": { "type": "integer" }
        }),
        &["severity", "message", "offset", "end", "line", "column"],
    );
    object(
        json!({
            "ok": { "type": "boolean", "description": "False when there is an error" },
            "issues": array_of(issue)
        }),
        &["ok", "issues"],
    )
}

fn access_output() -> Value {
    object(
        json!({
            "request": { "type": "string", "description": "Pass back as request to keep waiting" },
            "status": { "type": "string", "enum": ["pending", "granted", "denied", "revoked"] },
            "table": { "type": "string", "description": "Granted temp table to read" },
            "reason": { "type": "string", "description": "Why the user denied it, if they said" }
        }),
        &["request", "status"],
    )
}

fn granted_list_output() -> Value {
    let column = object(
        json!({
            "name": { "type": "string" },
            "type": { "type": "string" },
            "key": { "type": "string" }
        }),
        &["name", "type"],
    );
    let table = object(
        json!({
            "name": { "type": "string" },
            "rows": { "type": "integer" },
            "columns": array_of(column),
            "granted_at": { "type": "string" },
            "query": { "type": "string" }
        }),
        &["name", "rows", "columns", "granted_at", "query"],
    );
    object(
        json!({ "tables": array_of(table), "hint": { "type": "string" } }),
        &["tables"],
    )
}

fn granted_rows_output() -> Value {
    object(
        json!({
            "table": { "type": "string" },
            "rows": array_of(json!({ "type": "object" })),
            "total": { "type": "integer" },
            "offset": { "type": "integer" },
            "next_offset": { "type": ["integer", "null"], "description": "Null on the last page" }
        }),
        &["table", "rows", "total", "offset", "next_offset"],
    )
}

fn table_list_output() -> Value {
    let named = |extra: Value, required: &[&str]| {
        let mut properties = json!({ "name": { "type": "string" } });
        for (key, value) in extra.as_object().into_iter().flatten() {
            properties[key] = value.clone();
        }
        object(properties, required)
    };
    let table = named(
        json!({
            "keys": array_of(named(json!({ "role": { "type": "string" } }), &["name", "role"])),
            "kind": { "type": "string", "description": "dynamodb, local, or temp" },
            "granted": { "type": "boolean" },
            "indexes": array_of(named(
                json!({
                    "kind": { "type": "string" },
                    "hashKey": { "type": "string" },
                    "rangeKey": { "type": "string" }
                }),
                &["name", "kind", "hashKey"],
            )),
            "attributes": array_of(named(json!({ "type": { "type": "string" } }), &["name", "type"]))
        }),
        &["name", "keys"],
    );
    object(
        json!({
            "tables": array_of(table),
            "note": { "type": "string" },
            "cache": object(
                json!({
                    "text": { "type": "string" },
                    "fromCache": { "type": "boolean" },
                    "savedAtMs": { "type": ["integer", "null"] },
                    "refreshing": { "type": "boolean" }
                }),
                &["text", "fromCache", "refreshing"],
            )
        }),
        &["tables", "note", "cache"],
    )
}

fn describe_output() -> Value {
    let index = object(
        json!({
            "name": { "type": "string" },
            "kind": { "type": "string", "enum": ["local", "global"] },
            "hashKey": { "type": "string" },
            "rangeKey": { "type": ["string", "null"] }
        }),
        &["name", "kind", "hashKey"],
    );
    let table = object(
        json!({
            "name": { "type": "string" },
            "schema": { "type": "string", "description": "CREATE TABLE statement" },
            "hashKey": { "type": "string" },
            "rangeKey": { "type": ["string", "null"] },
            "attributes": array_of(json!({ "type": "string" })),
            "indexes": array_of(index),
            "status": { "type": "string" },
            "fromCache": { "type": "boolean" },
            "granted": { "type": "boolean" },
            "error": { "type": "string", "description": "Set instead of the rest when this table could not be described" }
        }),
        &["name"],
    );
    object(json!({ "tables": array_of(table) }), &["tables"])
}

fn file_list_output() -> Value {
    let file = object(
        json!({ "path": { "type": "string" }, "name": { "type": "string" } }),
        &["path", "name"],
    );
    object(json!({ "files": array_of(file) }), &["files"])
}

fn file_output() -> Value {
    object(
        json!({ "path": { "type": "string" }, "text": { "type": "string" } }),
        &["path", "text"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CliConfig;
    use crate::history::HistoryManager;
    use crate::session::RuntimeEngine;
    use crate::table_cache::{CacheEndpoint, DiskTableCache};
    use crate::throttle::TableLimits;
    use dql_engine::SharedTableCache;
    use serde_json::json;
    use std::path::Path;

    fn server(root: &Path) -> McpServer {
        let _ = std::fs::create_dir_all(root);
        McpServer::new(
            Session {
                config: CliConfig::load(),
                engine: RuntimeEngine::in_memory(true),
                local_endpoint: None,
                region: "us-west-1".to_string(),
                history: HistoryManager::new(),
                throttle: TableLimits::default(),
                table_disk: None,
                workspace: std::env::temp_dir(),
                connection_key: "memory|us-west-1".to_string(),
                serves_mcp: false,
            },
            root.to_path_buf(),
        )
    }

    fn attach_cache(server: &mut McpServer, dir: &Path) {
        let cache = DiskTableCache::open_at(
            dir.join("cache"),
            CacheEndpoint {
                region: "us-west-1".to_string(),
                host: Some("localhost".to_string()),
                port: 8000,
                allow_select_scan: true,
            },
        );
        server.session.table_disk = Some(cache.clone());
        server
            .session
            .engine
            .set_table_cache(Some(cache as SharedTableCache));
    }

    fn rpc(server: &mut McpServer, id: i64, method: &str, params: Value) -> Value {
        let line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        })
        .to_string();
        let response = server.handle_line(&line).expect("response");
        serde_json::from_str(&response).expect("json")
    }

    fn init(server: &mut McpServer) {
        let response = rpc(
            server,
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "0" }
            }),
        );
        assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
        let instructions = response["result"]["instructions"].as_str().unwrap();
        let workspace = absolute_dir(&server.root).display().to_string();
        assert!(
            instructions.contains(&workspace)
                && instructions.contains("prefer local file edits")
                && instructions.contains(
                    "prefer the MCP tools create_query_file, read_query_file, and update_query_file"
                ),
            "{instructions}"
        );
        assert!(server
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
    }

    fn tool_body(response: &Value) -> Value {
        assert!(response.get("error").is_none(), "{response}");
        assert_eq!(response["result"]["isError"], false, "{response}");
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        serde_json::from_str(text).expect("tool json")
    }

    #[test]
    fn request_access_is_a_tool_error_on_stdio() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        init(&mut server);
        let response = rpc(
            &mut server,
            2,
            "tools/call",
            json!({
                "name": "request_access",
                "arguments": { "query": "SCAN * FROM people" }
            }),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("dqlrs web --mcp"), "{text}");
    }

    #[test]
    fn initialize_lists_the_web_tools() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        let early = rpc(&mut server, 1, "tools/list", json!({}));
        assert_eq!(early["error"]["code"], -32002);

        init(&mut server);
        let listed = rpc(&mut server, 2, "tools/list", json!({}));
        let names = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "help",
                "global_search",
                "lint_query",
                "lint_query_file",
                "request_access",
                "list_granted_tables",
                "read_granted_table",
                "list_tables",
                "describe_tables",
                "list_query_files",
                "create_query_file",
                "read_query_file",
                "update_query_file",
            ]
        );
    }

    #[test]
    fn help_lists_commands_and_one_topic() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        init(&mut server);
        let index = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({"name": "help", "arguments": {}}),
        ));
        assert_eq!(index["title"], "Available commands");
        assert!(index["text"].as_str().unwrap().contains("select"));
        let select = tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({"name": "help", "arguments": {"topic": "SELECT;"}}),
        ));
        assert_eq!(select["topic"], "select");
        assert_eq!(select["title"], "HELP select");
        assert!(select["text"].as_str().unwrap().contains("SELECT"));
        let blocks = select["blocks"].as_array().unwrap();
        assert!(blocks.iter().any(|block| block["kind"] == "code"));
        let alias = tool_body(&rpc(
            &mut server,
            4,
            "tools/call",
            json!({"name": "help", "arguments": {"topic": "options"}}),
        ));
        assert_eq!(alias["topic"], "opt");
        let missing = rpc(
            &mut server,
            5,
            "tools/call",
            json!({"name": "help", "arguments": {"topic": "nope"}}),
        );
        assert_eq!(missing["result"]["isError"], true);
        let text = missing["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No help available for nope"), "{text}");
        let bad = rpc(
            &mut server,
            6,
            "tools/call",
            json!({"name": "help", "arguments": {"topic": 1}}),
        );
        assert_eq!(bad["result"]["isError"], true);
    }

    #[test]
    fn lint_query_flags_a_select_the_engine_would_reject() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        server.session.config.allow_select_scan = false;
        init(&mut server);
        let report = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({
                "name": "lint_query",
                "arguments": {
                    "text": "CREATE TABLE shelf (id STRING HASH KEY);\nSELECT * FROM shelf;\n"
                }
            }),
        ));
        assert_eq!(report["ok"], false);
        let message = report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["message"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(message.contains("indexed WHERE"), "{message}");
    }

    #[test]
    fn lint_query_file_checks_a_workspace_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        server.session.config.allow_select_scan = false;
        init(&mut server);
        tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({
                "name": "create_query_file",
                "arguments": {
                    "path": "queries/shelf.dql",
                    "text": "CREATE TABLE shelf (id STRING HASH KEY);\nSELECT * FROM shelf;\n"
                }
            }),
        ));
        let report = tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({
                "name": "lint_query_file",
                "arguments": { "path": "queries/shelf.dql" }
            }),
        ));
        assert_eq!(report["ok"], false);
        let message = report["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["message"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(message.contains("indexed WHERE"), "{message}");

        let missing = rpc(
            &mut server,
            4,
            "tools/call",
            json!({
                "name": "lint_query_file",
                "arguments": {}
            }),
        );
        assert_eq!(missing["result"]["isError"], true);
    }

    #[test]
    fn lint_tools_do_not_run_queries() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        server.session.config.allow_select_scan = false;
        init(&mut server);
        server
            .session
            .engine
            .execute_script(
                "CREATE TABLE shelf (id STRING HASH KEY);\nINSERT INTO shelf (id, title) VALUES ('a', 'kept');\n",
            )
            .unwrap();
        let before = server
            .session
            .engine
            .execute_script("SELECT * FROM shelf WHERE id = 'a';")
            .unwrap();
        let tables = server.session.engine.list_tables().unwrap();
        let count = server.session.engine.table_item_count("shelf");
        let capacity = server.session.engine.statement_capacity();

        let script = "\
CREATE TABLE other (id STRING HASH KEY);
INSERT INTO shelf (id, title) VALUES ('b', 'new');
UPDATE shelf SET title = 'changed' WHERE id = 'a';
DELETE FROM shelf WHERE id = 'a';
SELECT title FROM shelf WHERE id = 'a';
SELECT * FROM shelf;
SCAN * FROM shelf;
DROP TABLE shelf;
DROP TABLE other;
";
        let inline = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({
                "name": "lint_query",
                "arguments": { "text": script }
            }),
        ));
        assert_eq!(inline["ok"], false);
        assert_eq!(server.session.engine.list_tables().unwrap(), tables);
        assert_eq!(server.session.engine.table_item_count("shelf"), count);
        assert_eq!(server.session.engine.table_item_count("other"), 0);
        assert_eq!(server.session.engine.statement_capacity(), capacity);

        tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({
                "name": "create_query_file",
                "arguments": { "path": "queries/live.dql", "text": script }
            }),
        ));
        let from_file = tool_body(&rpc(
            &mut server,
            4,
            "tools/call",
            json!({
                "name": "lint_query_file",
                "arguments": { "path": "queries/live.dql" }
            }),
        ));
        assert_eq!(from_file["ok"], false);
        assert_eq!(server.session.engine.list_tables().unwrap(), tables);
        assert_eq!(server.session.engine.table_item_count("shelf"), count);
        assert_eq!(server.session.engine.table_item_count("other"), 0);
        assert_eq!(server.session.engine.statement_capacity(), capacity);
        let after = server
            .session
            .engine
            .execute_script("SELECT * FROM shelf WHERE id = 'a';")
            .unwrap();
        assert_eq!(after, before);
    }

    #[test]
    fn query_files_round_trip_and_show_up_in_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        init(&mut server);

        let created = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({
                "name": "create_query_file",
                "arguments": {
                    "path": "queries/orders.dql",
                    "text": "SELECT * FROM shelf_orders WHERE id = 'a';\n"
                }
            }),
        ));
        assert_eq!(created["path"], "queries/orders.dql");

        let read = tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({"name": "read_query_file", "arguments": {"path": "queries/orders.dql"}}),
        ));
        assert!(read["text"].as_str().unwrap().contains("shelf_orders"));

        let updated = tool_body(&rpc(
            &mut server,
            4,
            "tools/call",
            json!({
                "name": "update_query_file",
                "arguments": {
                    "path": "queries/orders",
                    "text": "SELECT status FROM shelf_orders WHERE id = 'a';\n"
                }
            }),
        ));
        assert_eq!(updated["path"], "queries/orders.dql");

        let duplicate = rpc(
            &mut server,
            5,
            "tools/call",
            json!({"name": "create_query_file", "arguments": {"path": "queries/orders.dql"}}),
        );
        assert_eq!(duplicate["result"]["isError"], true);

        let files = tool_body(&rpc(
            &mut server,
            6,
            "tools/call",
            json!({"name": "list_query_files", "arguments": {}}),
        ));
        assert_eq!(files["files"][0]["path"], "queries/orders.dql");

        let found = tool_body(&rpc(
            &mut server,
            7,
            "tools/call",
            json!({"name": "global_search", "arguments": {"query": "shelf_orders"}}),
        ));
        let queries = found["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "query")
            .collect::<Vec<_>>();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0]["path"], "queries/orders.dql");

        std::fs::write(dir.path().join("users.csv"), "id,name\na,ada\n").unwrap();
        std::fs::write(dir.path().join("cities.json"), "[{\"id\":\"a\"}]\n").unwrap();
        let files = tool_body(&rpc(
            &mut server,
            8,
            "tools/call",
            json!({"name": "list_query_files", "arguments": {}}),
        ));
        let paths = files["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["queries/orders.dql"]);
        for (id, path) in [(9, "users.csv"), (10, "cities.json"), (11, "notes.txt")] {
            let rejected = rpc(
                &mut server,
                id,
                "tools/call",
                json!({"name": "read_query_file", "arguments": {"path": path}}),
            );
            assert_eq!(rejected["result"]["isError"], true, "{rejected}");
            let text = rejected["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("only .dql files can be read"), "{text}");
        }
        let csv = std::fs::read(dir.path().join("users.csv")).unwrap();
        let json = std::fs::read(dir.path().join("cities.json")).unwrap();
        for (id, name, path) in [
            (12, "update_query_file", "users.csv"),
            (13, "update_query_file", "cities.json"),
            (14, "create_query_file", "more.csv"),
            (15, "create_query_file", "more.json"),
        ] {
            let rejected = rpc(
                &mut server,
                id,
                "tools/call",
                json!({
                    "name": name,
                    "arguments": { "path": path, "text": "changed\n" }
                }),
            );
            assert_eq!(rejected["result"]["isError"], true, "{rejected}");
            let text = rejected["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("only .dql files can be changed"), "{text}");
        }
        assert_eq!(std::fs::read(dir.path().join("users.csv")).unwrap(), csv);
        assert_eq!(std::fs::read(dir.path().join("cities.json")).unwrap(), json);
        assert!(!dir.path().join("more.csv").exists());
        assert!(!dir.path().join("more.csv.dql").exists());
        assert!(!dir.path().join("more.json.dql").exists());
    }

    #[test]
    fn list_and_describe_use_the_saved_definition() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        attach_cache(&mut server, cache.path());
        server
            .session
            .engine
            .execute_script(
                "CREATE TABLE shelf_orders (id STRING HASH KEY, sk STRING RANGE KEY) GLOBAL INDEX ('by_shelf', shelf STRING, id STRING);",
            )
            .expect("create");
        init(&mut server);

        let listed = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({"name": "list_tables", "arguments": {"pattern": "shelf*"}}),
        ));
        assert_eq!(listed["tables"][0]["name"], "shelf_orders");

        let described = tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({"name": "describe_tables", "arguments": {"table": "shelf_orders"}}),
        ));
        let table = &described["tables"][0];
        assert_eq!(table["hashKey"], "id");
        assert_eq!(table["fromCache"], true);
        assert!(table["schema"].as_str().unwrap().contains("by_shelf"));
        let indexes = table["indexes"].as_array().unwrap();
        assert_eq!(indexes[0]["name"], "by_shelf");
        assert_eq!(indexes[0]["hashKey"], "shelf");

        let refreshed = tool_body(&rpc(
            &mut server,
            4,
            "tools/call",
            json!({
                "name": "describe_tables",
                "arguments": {"tables": ["shelf_orders"], "refresh": true}
            }),
        ));
        assert_eq!(refreshed["tables"][0]["fromCache"], false);

        let found = tool_body(&rpc(
            &mut server,
            5,
            "tools/call",
            json!({"name": "global_search", "arguments": {"query": "shelf"}}),
        ));
        let titles = found["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["kind"].as_str().unwrap(),
                    item["title"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert!(titles.contains(&("index", "by_shelf")));
        assert!(titles.contains(&("column", "shelf")));
    }

    #[test]
    fn web_hint_names_the_mcp_pill_and_url() {
        let hint = web_mcp_hint("127.0.0.1:8765");
        assert!(hint.contains("The MCP pill turns it on"));
        assert!(hint.contains("http://127.0.0.1:8765/mcp"));
        assert!(!hint.contains("--mcp"));
    }

    #[test]
    fn http_config_is_ready_for_cursor_and_claude() {
        let text = http_client_config("http://127.0.0.1:9000/mcp", "abc123");
        assert!(text.contains("Cursor (.cursor/mcp.json)"));
        assert!(text.contains("Claude (.mcp.json)"));
        assert!(text.contains("\"url\": \"http://127.0.0.1:9000/mcp\""));
        assert!(text.contains("\"Authorization\": \"Bearer abc123\""));
        assert!(text.contains("\"type\": \"http\""));
        let cursor = text.split("Claude").next().unwrap();
        assert!(!cursor.contains("\"type\""));
    }

    #[test]
    fn stdio_config_records_the_workspace_and_local_endpoint() {
        let text = stdio_client_config(
            "/usr/local/bin/dqlrs",
            Path::new("/work/queries"),
            "us-west-1",
            Some(("localhost", 8000)),
            false,
        );
        assert!(text.contains("Cursor (.cursor/mcp.json)"));
        assert!(text.contains("Claude"));
        assert!(text.contains("\"command\": \"/usr/local/bin/dqlrs\""));
        assert!(text.contains("\"--dir\""));
        assert!(text.contains("\"/work/queries\""));
        assert!(text.contains("\"localhost\""));
        assert!(text.contains("\"8000\""));
        assert!(text.contains("\"us-west-1\""));
        assert!(!text.contains("DQL_BACKEND"));
    }

    #[test]
    fn granted_temp_tables_can_be_listed_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        init(&mut server);
        let empty = tool_body(&rpc(
            &mut server,
            2,
            "tools/call",
            json!({"name": "list_granted_tables", "arguments": {}}),
        ));
        assert_eq!(empty["tables"].as_array().unwrap().len(), 0);
        assert!(empty["hint"].as_str().unwrap().contains("GRANT MCP READ"));

        server
            .session
            .engine
            .execute_script(
                "CREATE TABLE orders (id STRING HASH KEY, status STRING);
                 INSERT INTO orders (id, status) VALUES ('1', 'late'), ('2', 'ok'), ('3', 'late');
                 CREATE TEMPTABLE late_orders AS (SCAN * FROM orders WHERE status = 'late');
                 GRANT MCP READ ON TEMPTABLE late_orders;",
            )
            .unwrap();

        let listed = tool_body(&rpc(
            &mut server,
            3,
            "tools/call",
            json!({"name": "list_granted_tables", "arguments": {}}),
        ));
        assert_eq!(listed["tables"][0]["name"], "late_orders");
        assert_eq!(listed["tables"][0]["rows"], 2);
        assert!(listed["tables"][0]["query"]
            .as_str()
            .unwrap()
            .contains("status"));

        let tables = tool_body(&rpc(
            &mut server,
            4,
            "tools/call",
            json!({"name": "list_tables", "arguments": {}}),
        ));
        let late = tables["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|table| table["name"] == "late_orders")
            .expect("late_orders");
        assert_eq!(late["granted"], true);
        let orders = tables["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|table| table["name"] == "orders")
            .expect("orders");
        assert!(orders.get("granted").is_none());

        let described = tool_body(&rpc(
            &mut server,
            5,
            "tools/call",
            json!({
                "name": "describe_tables",
                "arguments": { "table": "late_orders" }
            }),
        ));
        assert_eq!(described["tables"][0]["granted"], true);

        let page = tool_body(&rpc(
            &mut server,
            6,
            "tools/call",
            json!({
                "name": "read_granted_table",
                "arguments": { "table": "late_orders", "limit": 1, "offset": 0 }
            }),
        ));
        assert_eq!(page["total"], 2);
        assert_eq!(page["rows"].as_array().unwrap().len(), 1);
        assert_eq!(page["next_offset"], 1);
        let rest = tool_body(&rpc(
            &mut server,
            7,
            "tools/call",
            json!({
                "name": "read_granted_table",
                "arguments": { "table": "late_orders", "limit": 1, "offset": 1 }
            }),
        ));
        assert!(rest["next_offset"].is_null());

        let projected = tool_body(&rpc(
            &mut server,
            8,
            "tools/call",
            json!({
                "name": "read_granted_table",
                "arguments": {
                    "table": "late_orders",
                    "attributes": ["status"]
                }
            }),
        ));
        assert!(projected["rows"][0].get("id").is_none());
        assert!(projected["rows"][0].get("status").is_some());

        let bad_limit = rpc(
            &mut server,
            9,
            "tools/call",
            json!({
                "name": "read_granted_table",
                "arguments": { "table": "late_orders", "limit": 1001 }
            }),
        );
        assert_eq!(bad_limit["result"]["isError"], true);
        let bad_attrs = rpc(
            &mut server,
            10,
            "tools/call",
            json!({
                "name": "read_granted_table",
                "arguments": { "table": "late_orders", "attributes": "status" }
            }),
        );
        assert_eq!(bad_attrs["result"]["isError"], true);

        let ungranted = rpc(
            &mut server,
            11,
            "tools/call",
            json!({"name": "read_granted_table", "arguments": {"table": "orders"}}),
        );
        assert_eq!(ungranted["result"]["isError"], true);
        assert!(ungranted["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("is not granted"));

        server
            .session
            .engine
            .execute_script("REVOKE MCP READ ON TEMPTABLE late_orders;")
            .unwrap();
        let revoked = rpc(
            &mut server,
            12,
            "tools/call",
            json!({"name": "read_granted_table", "arguments": {"table": "late_orders"}}),
        );
        assert_eq!(revoked["result"]["isError"], true);

        server
            .session
            .engine
            .execute_script(
                "GRANT MCP READ ON TEMPTABLE late_orders;
                 DROP TEMPTABLE late_orders;
                 CREATE TEMPTABLE late_orders AS (SCAN * FROM orders WHERE status = 'late');",
            )
            .unwrap();
        let recreated = rpc(
            &mut server,
            13,
            "tools/call",
            json!({"name": "read_granted_table", "arguments": {"table": "late_orders"}}),
        );
        assert_eq!(recreated["result"]["isError"], true);
    }

    #[test]
    fn stdio_config_keeps_a_memory_backend_in_env() {
        let text = stdio_client_config("dqlrs", Path::new("queries"), "us-west-1", None, true);
        assert!(text.contains("\"DQL_BACKEND\": \"memory\""));
        assert!(text.contains("queries"));
        assert!(!text.contains("\"-H\""));
    }

    /// Enough of JSON Schema for the output schemas above: type, enum, required, properties
    /// and items. A failure names the path.
    fn conforms(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
        if let Some(kinds) = schema.get("type") {
            let kinds: Vec<&str> = match kinds {
                Value::String(kind) => vec![kind.as_str()],
                Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            };
            let fits = kinds.iter().any(|kind| match *kind {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "string" => value.is_string(),
                "integer" => value.is_u64() || value.is_i64(),
                "number" => value.is_number(),
                "boolean" => value.is_boolean(),
                "null" => value.is_null(),
                _ => false,
            });
            if !fits {
                return Err(format!("{at}: {value} is not {kinds:?}"));
            }
        }
        if let Some(choices) = schema.get("enum").and_then(Value::as_array) {
            if !choices.contains(value) {
                return Err(format!("{at}: {value} is not one of {choices:?}"));
            }
        }
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if value.get(key).is_none() {
                    return Err(format!("{at}: missing {key}"));
                }
            }
        }
        if let (Some(properties), Some(fields)) = (
            schema.get("properties").and_then(Value::as_object),
            value.as_object(),
        ) {
            for (key, field) in fields {
                if let Some(inner) = properties.get(key) {
                    conforms(inner, field, &format!("{at}.{key}"))?;
                }
            }
        }
        if let (Some(items), Some(values)) = (schema.get("items"), value.as_array()) {
            for (index, item) in values.iter().enumerate() {
                conforms(items, item, &format!("{at}[{index}]"))?;
            }
        }
        Ok(())
    }

    #[test]
    fn every_tool_has_a_title_hints_and_an_output_schema() {
        for tool in tool_definitions() {
            let name = tool["name"].as_str().unwrap();
            assert!(
                tool["title"]
                    .as_str()
                    .is_some_and(|title| !title.is_empty()),
                "{name}"
            );
            assert_eq!(tool["annotations"]["title"], tool["title"], "{name}");
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(tool["annotations"][hint].is_boolean(), "{name} {hint}");
            }
            assert_eq!(tool["outputSchema"]["type"], "object", "{name}");
            let writes = ["create_query_file", "update_query_file", "request_access"];
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                !writes.contains(&name),
                "{name}"
            );
        }
        let destructive = tool_definitions()
            .into_iter()
            .filter(|tool| tool["annotations"]["destructiveHint"] == true)
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(destructive, vec!["update_query_file"]);
    }

    #[test]
    fn every_successful_result_matches_its_output_schema() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        attach_cache(&mut server, cache.path());
        server
            .session
            .engine
            .execute_script(
                "CREATE TABLE orders (id STRING HASH KEY, sk STRING RANGE KEY) GLOBAL INDEX ('by_status', status STRING, id STRING);
                 INSERT INTO orders (id, sk, status) VALUES ('1', 'a', 'late'), ('2', 'b', 'ok');
                 CREATE TEMPTABLE late_orders AS (SCAN * FROM orders WHERE status = 'late');
                 GRANT MCP READ ON TEMPTABLE late_orders;",
            )
            .unwrap();
        init(&mut server);
        let schemas = tool_definitions()
            .into_iter()
            .map(|tool| {
                (
                    tool["name"].as_str().unwrap().to_string(),
                    tool["outputSchema"].clone(),
                )
            })
            .collect::<std::collections::HashMap<_, _>>();
        let calls = [
            ("help", json!({})),
            ("help", json!({"topic": "select"})),
            (
                "create_query_file",
                json!({"path": "q/orders.dql", "text": "SCAN * FROM orders;"}),
            ),
            ("read_query_file", json!({"path": "q/orders.dql"})),
            (
                "update_query_file",
                json!({"path": "q/orders.dql", "text": "SCAN FROM;"}),
            ),
            ("list_query_files", json!({})),
            ("global_search", json!({"query": "orders"})),
            ("lint_query", json!({"text": "SCAN * FROM orders;"})),
            ("lint_query", json!({"text": "SCAN FROM;"})),
            ("lint_query_file", json!({"path": "q/orders.dql"})),
            ("list_tables", json!({})),
            ("describe_tables", json!({"tables": ["orders", "missing"]})),
            ("list_granted_tables", json!({})),
            ("read_granted_table", json!({"table": "late_orders"})),
        ];
        for (id, (name, arguments)) in calls.into_iter().enumerate() {
            let response = rpc(
                &mut server,
                id as i64 + 2,
                "tools/call",
                json!({"name": name, "arguments": arguments}),
            );
            assert_eq!(response["result"]["isError"], false, "{name}: {response}");
            let structured = &response["result"]["structuredContent"];
            conforms(&schemas[name], structured, name).unwrap_or_else(|err| panic!("{err}"));
        }
    }

    #[test]
    fn lint_query_asks_for_text_or_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server(dir.path());
        init(&mut server);
        let response = rpc(
            &mut server,
            2,
            "tools/call",
            json!({"name": "lint_query", "arguments": {}}),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(
            response["result"].get("structuredContent").is_none(),
            "{response}"
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let body: Value = serde_json::from_str(text).unwrap();
        assert_eq!(body["error"], "Pass query text or query file path.");
    }

    #[test]
    fn access_output_schema_fits_every_answer() {
        let schema = access_output();
        for answer in [
            json!({"request": "r1", "status": "pending"}),
            json!({"request": "r1", "status": "granted", "table": "mcp_r1"}),
            json!({"request": "r1", "status": "denied", "reason": "too wide"}),
            json!({"request": "r1", "status": "revoked", "table": "mcp_r1"}),
        ] {
            conforms(&schema, &answer, "request_access").unwrap();
        }
    }
}
