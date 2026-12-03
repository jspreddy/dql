//! Local web UI served by `dqlrs web`.
//!
//! Browser assets live in `dqlrs-web/static` and are compiled into the binary.
//! A checkout of that directory is preferred at runtime so UI edits show up
//! without a rebuild. The installed binary falls back to the embedded copy.

mod access;
mod browser_session;
mod classify;
pub(crate) mod dynamodb_local;
mod environment;
mod events;
pub(crate) mod files;
pub(crate) mod init;
pub(crate) mod lint;
mod mcp_stream;
mod presence;
pub(crate) mod progress;
mod query_cache;
pub(crate) mod search;
mod server;
pub(crate) mod shape;
mod structure;
pub(crate) mod table_read;

use std::net::SocketAddr;
use std::path::PathBuf;

use crate::session::Session;

pub fn run(
    session: Session,
    root: PathBuf,
    listen: SocketAddr,
    mcp: bool,
    load_tables: bool,
    persist_results: bool,
) -> color_eyre::Result<()> {
    server::serve(session, root, listen, mcp, load_tables, persist_results)
        .map_err(|err| color_eyre::eyre::eyre!("{err}"))
}
