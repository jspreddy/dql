use crate::session::Session;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;

thread_local! {
    static SHOULD_EXIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HISTORY_EDIT: std::cell::RefCell<Option<(String, PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

pub fn request_exit() {
    SHOULD_EXIT.with(|flag| flag.set(true));
}

pub fn take_exit_request() -> bool {
    SHOULD_EXIT.with(|flag| {
        let value = flag.get();
        flag.set(false);
        value
    })
}

/// Queue opening the history file in an external editor after the REPL restores
/// the terminal, then exits.
pub fn request_history_edit(editor: String, path: PathBuf) {
    HISTORY_EDIT.with(|cell| {
        *cell.borrow_mut() = Some((editor, path));
    });
    request_exit();
}

pub fn take_history_edit_request() -> Option<(String, PathBuf)> {
    HISTORY_EDIT.with(|cell| cell.borrow_mut().take())
}

pub fn version(
    _session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    writeln!(out, "{}", env!("CARGO_PKG_VERSION")).map_err(|err| err.to_string())
}

/// `unlock`: ask for the cache key password again after a failed prompt, and turn the disk
/// caches back on for this session.
pub fn unlock(
    session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    match crate::cache_seal::retry_terminal_unlock()? {
        crate::cache_seal::Retry::AlreadyUnlocked => {
            writeln!(out, "The cache key is already unlocked.").map_err(|err| err.to_string())
        }
        crate::cache_seal::Retry::Unlocked => {
            session.attach_connection_storage();
            writeln!(
                out,
                "Unlocked the cache key. Caches are on for this session."
            )
            .map_err(|err| err.to_string())
        }
    }
}

pub fn exit(
    _session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    _out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    request_exit();
    Ok(())
}

pub fn clear(
    _session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    _out: &mut dyn Write,
    repl: bool,
) -> Result<(), String> {
    if !repl {
        crossterm::execute!(
            io::stdout(),
            crossterm::terminal::Clear(crossterm::terminal::ClearType::All)
        )
        .map_err(|err| err.to_string())?;
    }
    Ok(())
}

pub fn shell(
    _session: &mut Session,
    args: &[String],
    _: &HashMap<String, String>,
    out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    if args.is_empty() {
        return Err("shell requires a command".to_string());
    }
    let output = Command::new(&args[0])
        .args(&args[1..])
        .output()
        .map_err(|err| err.to_string())?;
    out.write_all(&output.stdout)
        .map_err(|err| err.to_string())?;
    io::stderr()
        .write_all(&output.stderr)
        .map_err(|err| err.to_string())?;
    Ok(())
}

pub fn whoami(
    session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    writeln!(out, "{}", session.engine.session_identity()).map_err(|err| err.to_string())
}

pub fn watch_disabled(
    _session: &mut Session,
    _: &[String],
    _: &HashMap<String, String>,
    out: &mut dyn Write,
    _repl: bool,
) -> Result<(), String> {
    writeln!(
        out,
        "watch is not enabled in this build (rebuild with --features watch)"
    )
    .map_err(|err| err.to_string())
}
