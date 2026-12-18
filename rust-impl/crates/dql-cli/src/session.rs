use crate::config::CliConfig;
use dql_engine::{
    Engine, EngineError, FragmentEngine, LastQueryContext, SdkBackend, SdkConfig, StatementResult,
    TableCacheStore,
};
use dql_output::{render_result, DisplayMode, OutputConfig, RichContext};
use std::env;
use std::io;

pub const REGIONS: &[&str] = &[
    "us-east-1",
    "us-west-2",
    "us-west-1",
    "eu-west-1",
    "eu-central-1",
    "ap-southeast-1",
    "ap-southeast-2",
    "ap-northeast-1",
    "sa-east-1",
];

/// Returns true when `DQL_BACKEND=memory` requests the offline in-memory backend.
pub fn memory_backend_requested() -> bool {
    env::var("DQL_BACKEND")
        .map(|value| value.eq_ignore_ascii_case("memory"))
        .unwrap_or(false)
}

#[allow(clippy::large_enum_variant)]
pub enum RuntimeEngine {
    Memory(FragmentEngine<dql_engine::MemoryBackend>),
    Remote(FragmentEngine<SdkBackend>),
}

impl RuntimeEngine {
    /// In-memory backend for tests and `DQL_BACKEND=memory`.
    pub fn in_memory(allow_select_scan: bool) -> Self {
        Self::Memory(FragmentEngine::new(
            Engine::new(dql_engine::MemoryBackend::new()).with_allow_select_scan(allow_select_scan),
        ))
    }

    fn connect_sdk(config: SdkConfig, allow_select_scan: bool) -> Result<Self, EngineError> {
        let backend = SdkBackend::connect(config)?;
        Ok(Self::Remote(FragmentEngine::new(
            Engine::new(backend).with_allow_select_scan(allow_select_scan),
        )))
    }

    /// Build the runtime engine for CLI startup.
    ///
    /// - `-H` / host set → DynamoDB Local (`SdkBackend`)
    /// - `DQL_BACKEND=memory` and no host → in-memory backend
    /// - otherwise → live AWS (`SdkBackend` + default credential chain)
    pub fn build(
        region: &str,
        host: Option<&str>,
        port: u16,
        allow_select_scan: bool,
    ) -> Result<Self, EngineError> {
        Self::build_with_preference(
            region,
            host,
            port,
            allow_select_scan,
            memory_backend_requested(),
        )
    }

    /// Like [`build`](Self::build) but with an explicit memory preference (for tests).
    pub fn build_with_preference(
        region: &str,
        host: Option<&str>,
        port: u16,
        allow_select_scan: bool,
        prefer_memory: bool,
    ) -> Result<Self, EngineError> {
        if let Some(host) = host {
            Self::connect_sdk(SdkConfig::local(region, host, port), allow_select_scan)
        } else if prefer_memory {
            Ok(Self::in_memory(allow_select_scan))
        } else {
            Self::connect_sdk(SdkConfig::aws(region), allow_select_scan)
        }
    }

    pub fn is_memory(&self) -> bool {
        matches!(self, Self::Memory(_))
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub fn is_temp_table(&self, name: &str) -> bool {
        match self {
            Self::Memory(engine) => engine.inner().is_temp_table(name),
            Self::Remote(engine) => engine.inner().is_temp_table(name),
        }
    }

    pub fn temp_table_page(
        &self,
        name: &str,
        offset: usize,
        limit: usize,
    ) -> Option<(Vec<dql_engine::Item>, usize)> {
        match self {
            Self::Memory(engine) => engine.inner().temp_table_page(name, offset, limit),
            Self::Remote(engine) => engine.inner().temp_table_page(name, offset, limit),
        }
    }

    pub fn temp_table_granted(&self, name: &str) -> bool {
        match self {
            Self::Memory(engine) => engine.inner().temp_table_granted(name),
            Self::Remote(engine) => engine.inner().temp_table_granted(name),
        }
    }

    pub fn granted_tables(&self) -> Vec<dql_engine::GrantInfo> {
        match self {
            Self::Memory(engine) => engine.inner().granted_tables(),
            Self::Remote(engine) => engine.inner().granted_tables(),
        }
    }

    pub fn read_granted_table(
        &self,
        name: &str,
        limit: usize,
        offset: usize,
        attributes: Option<&[String]>,
    ) -> Result<dql_engine::GrantedPage, EngineError> {
        match self {
            Self::Memory(engine) => engine
                .inner()
                .read_granted_table(name, limit, offset, attributes),
            Self::Remote(engine) => engine
                .inner()
                .read_granted_table(name, limit, offset, attributes),
        }
    }

    pub fn partial(&self) -> bool {
        match self {
            Self::Memory(engine) => engine.partial(),
            Self::Remote(engine) => engine.partial(),
        }
    }

    pub fn reset_fragment(&mut self) {
        match self {
            Self::Memory(engine) => engine.reset(),
            Self::Remote(engine) => engine.reset(),
        }
    }

    pub fn execute_fragment(
        &mut self,
        fragment: &str,
    ) -> Result<Option<StatementResult>, EngineError> {
        match self {
            Self::Memory(engine) => engine.execute(fragment),
            Self::Remote(engine) => engine.execute(fragment),
        }
    }

    pub fn ls_report(
        &mut self,
        pattern: Option<&str>,
        refresh: bool,
        background: bool,
        metrics: bool,
    ) -> Result<dql_engine::LsReport, EngineError> {
        match self {
            Self::Memory(engine) => engine
                .inner_mut()
                .ls_report(pattern, refresh, background, metrics),
            Self::Remote(engine) => engine
                .inner_mut()
                .ls_report(pattern, refresh, background, metrics),
        }
    }

    pub fn execute_script(&mut self, input: &str) -> Result<StatementResult, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().execute(input),
            Self::Remote(engine) => engine.inner_mut().execute(input),
        }
    }

    /// Read and write units captured for the statement that just finished.
    pub fn statement_capacity(&self) -> (f64, f64) {
        let records = match self {
            Self::Memory(engine) => engine.inner().statement_capacity(),
            Self::Remote(engine) => engine.inner().statement_capacity(),
        };
        records.iter().fold((0.0, 0.0), |(read, write), record| {
            (read + record.read_units, write + record.write_units)
        })
    }

    pub fn last_query_context(&self) -> Option<&LastQueryContext> {
        match self {
            Self::Memory(engine) => engine.inner().last_query_context(),
            Self::Remote(engine) => engine.inner().last_query_context(),
        }
    }

    pub fn progress(&self) -> &dql_engine::ProgressSink {
        match self {
            Self::Memory(engine) => engine.inner().progress(),
            Self::Remote(engine) => engine.inner().progress(),
        }
    }

    pub fn cancel(&self) -> &dql_engine::CancelFlag {
        match self {
            Self::Memory(engine) => engine.inner().cancel(),
            Self::Remote(engine) => engine.inner().cancel(),
        }
    }

    pub fn rich_context(&self) -> Option<RichContext> {
        self.last_query_context().map(rich_context_from_engine)
    }

    pub fn region(&self) -> &str {
        match self {
            Self::Memory(_) => "memory",
            Self::Remote(engine) => engine.inner().backend().region(),
        }
    }

    /// Rebuild the engine for a new region and optional Local endpoint.
    ///
    /// Without a local endpoint this always connects to live AWS, which promotes
    /// an in-memory session to `Remote` (e.g. after `local off` or `use`).
    pub fn reconnect(
        &mut self,
        region: &str,
        local: Option<(String, u16)>,
        allow_select_scan: bool,
    ) -> Result<(), EngineError> {
        *self = if let Some((host, port)) = local {
            Self::connect_sdk(SdkConfig::local(region, host, port), allow_select_scan)?
        } else {
            Self::connect_sdk(SdkConfig::aws(region), allow_select_scan)?
        };
        Ok(())
    }

    pub fn session_identity(&self) -> String {
        match self {
            Self::Memory(_) => "memory".to_string(),
            Self::Remote(engine) => engine
                .inner()
                .backend()
                .session_identity()
                .unwrap_or_else(|_| "unknown".to_string()),
        }
    }

    pub fn caller_identity(&self) -> Result<dql_engine::CallerIdentity, EngineError> {
        match self {
            Self::Memory(_) => Err(EngineError::Runtime(
                "memory backend has no caller identity".to_string(),
            )),
            Self::Remote(engine) => engine.inner().backend().caller_identity(),
        }
    }

    pub fn with_memory_mut<R>(
        &mut self,
        f: impl FnOnce(&mut FragmentEngine<dql_engine::MemoryBackend>) -> R,
    ) -> Option<R> {
        match self {
            Self::Memory(engine) => Some(f(engine)),
            Self::Remote(_) => None,
        }
    }

    pub fn with_memory<R>(
        &self,
        f: impl FnOnce(&FragmentEngine<dql_engine::MemoryBackend>) -> R,
    ) -> Option<R> {
        match self {
            Self::Memory(engine) => Some(f(engine)),
            Self::Remote(_) => None,
        }
    }

    pub fn with_remote_mut<R>(
        &mut self,
        f: impl FnOnce(&mut FragmentEngine<SdkBackend>) -> R,
    ) -> Option<R> {
        match self {
            Self::Remote(engine) => Some(f(engine)),
            Self::Memory(_) => None,
        }
    }

    pub fn with_remote<R>(&self, f: impl FnOnce(&FragmentEngine<SdkBackend>) -> R) -> Option<R> {
        match self {
            Self::Remote(engine) => Some(f(engine)),
            Self::Memory(_) => None,
        }
    }

    pub fn set_table_cache(&mut self, cache: Option<dql_engine::SharedTableCache>) {
        match self {
            Self::Memory(engine) => engine.inner_mut().set_table_cache(cache),
            Self::Remote(engine) => engine.inner_mut().set_table_cache(cache),
        }
    }

    pub fn clear_local_tables(&mut self) -> Result<Vec<String>, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().clear_local_tables(),
            Self::Remote(engine) => engine.inner_mut().clear_local_tables(),
        }
    }

    pub fn virtual_table_names(&self) -> Vec<String> {
        match self {
            Self::Memory(engine) => engine.inner().virtual_table_names(),
            Self::Remote(engine) => engine.inner().virtual_table_names(),
        }
    }

    pub fn virtual_schema_line(&self, name: &str) -> Option<(&'static str, String)> {
        match self {
            Self::Memory(engine) => engine.inner().virtual_schema_line(name),
            Self::Remote(engine) => engine.inner().virtual_schema_line(name),
        }
    }

    pub fn set_file_base(&mut self, file_base: dql_engine::FileBase) {
        match self {
            Self::Memory(engine) => engine.inner_mut().set_file_base(file_base),
            Self::Remote(engine) => engine.inner_mut().set_file_base(file_base),
        }
    }

    pub fn set_local_store(
        &mut self,
        store: Option<std::sync::Arc<dyn dql_engine::LocalDefinitionStore>>,
    ) {
        match self {
            Self::Memory(engine) => engine.inner_mut().set_local_store(store),
            Self::Remote(engine) => engine.inner_mut().set_local_store(store),
        }
    }

    pub fn table_cache(&self) -> Option<dql_engine::SharedTableCache> {
        match self {
            Self::Memory(engine) => engine.inner().table_cache().cloned(),
            Self::Remote(engine) => engine.inner().table_cache().cloned(),
        }
    }

    pub fn list_tables(&self) -> Result<Vec<String>, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner().list_tables(),
            Self::Remote(engine) => engine.inner().list_tables(),
        }
    }

    pub fn cached_table_names(&mut self, refresh: bool) -> Result<Vec<String>, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().cached_table_names(refresh),
            Self::Remote(engine) => engine.inner_mut().cached_table_names(refresh),
        }
    }

    pub fn describe(
        &mut self,
        table: &str,
        refresh: bool,
    ) -> Result<Option<dql_models::TableMeta>, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().describe(table, refresh),
            Self::Remote(engine) => engine.inner_mut().describe(table, refresh),
        }
    }

    /// `dynamodb`, `local`, or `temp`. Does not list or describe the catalog.
    pub fn table_kind_name(&self, name: &str) -> &'static str {
        match self {
            Self::Memory(engine) => engine.inner().table_kind_name(name),
            Self::Remote(engine) => engine.inner().table_kind_name(name),
        }
    }

    pub fn cached_definition(&mut self, table: &str) -> Option<dql_models::TableMeta> {
        match self {
            Self::Memory(engine) => engine.inner_mut().cached_definition(table),
            Self::Remote(engine) => engine.inner_mut().cached_definition(table),
        }
    }

    pub fn refresh_cached_definitions(&mut self) -> Result<usize, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().refresh_cached_definitions(),
            Self::Remote(engine) => engine.inner_mut().refresh_cached_definitions(),
        }
    }

    pub fn names_from_cache(&self) -> bool {
        match self {
            Self::Memory(engine) => engine.inner().names_from_cache(),
            Self::Remote(engine) => engine.inner().names_from_cache(),
        }
    }

    pub fn names_saved_at_ms(&self) -> Option<u64> {
        match self {
            Self::Memory(engine) => engine.inner().names_saved_at_ms(),
            Self::Remote(engine) => engine.inner().names_saved_at_ms(),
        }
    }

    pub fn last_read_from_cache(&self) -> bool {
        match self {
            Self::Memory(engine) => engine.inner().last_read_from_cache(),
            Self::Remote(engine) => engine.inner().last_read_from_cache(),
        }
    }

    pub fn clear_table_cache(&mut self) {
        match self {
            Self::Memory(engine) => engine.inner_mut().clear_table_cache(),
            Self::Remote(engine) => engine.inner_mut().clear_table_cache(),
        }
    }

    pub fn describe_all(
        &mut self,
        refresh: bool,
    ) -> Result<Vec<dql_models::TableMeta>, EngineError> {
        match self {
            Self::Memory(engine) => engine.inner_mut().describe_all(refresh),
            Self::Remote(engine) => engine.inner_mut().describe_all(refresh),
        }
    }

    /// Describe a table and optionally attach CloudWatch consumed capacity.
    pub fn describe_with_metrics(
        &mut self,
        table: &str,
        refresh: bool,
        metrics: bool,
    ) -> Result<Option<dql_models::TableMeta>, EngineError> {
        let mut meta = self.describe(table, refresh)?;
        if metrics {
            if let Some(meta) = meta.as_mut() {
                self.attach_cloudwatch_metrics(meta)?;
            }
        }
        Ok(meta)
    }

    pub fn attach_cloudwatch_metrics(
        &self,
        meta: &mut dql_models::TableMeta,
    ) -> Result<(), EngineError> {
        match self {
            Self::Memory(_) => {
                // In-memory / offline: no CloudWatch.
                Ok(())
            }
            Self::Remote(engine) => engine.inner().backend().attach_cloudwatch_metrics(meta),
        }
    }

    pub fn is_local_or_memory(&self) -> bool {
        match self {
            Self::Memory(_) => true,
            Self::Remote(engine) => engine.inner().backend().is_local(),
        }
    }

    pub fn table_item_estimate(&self, table: &str, index: Option<&str>) -> Option<u64> {
        match self {
            Self::Memory(engine) => engine.inner().table_item_estimate(table, index),
            Self::Remote(engine) => engine.inner().table_item_estimate(table, index),
        }
    }

    pub fn table_item_count(&self, table: &str) -> usize {
        match self {
            Self::Memory(engine) => engine.inner().table_item_count(table),
            Self::Remote(engine) => engine.inner().table_item_count(table),
        }
    }

    pub fn set_rate_limit_option(&mut self, limit: Option<dql_engine::RateLimit>) {
        match self {
            Self::Memory(engine) => engine.inner_mut().set_rate_limit_option(limit),
            Self::Remote(engine) => engine.inner_mut().set_rate_limit_option(limit),
        }
    }

    pub fn apply_allow_select_scan(&mut self, allow: bool) {
        match self {
            Self::Memory(engine) => engine.inner_mut().set_allow_select_scan(allow),
            Self::Remote(engine) => engine.inner_mut().set_allow_select_scan(allow),
        }
    }
}

pub fn rich_context_from_engine(context: &LastQueryContext) -> RichContext {
    let index = context.index.as_ref();
    RichContext {
        important_columns: context.important_columns(),
        preserve_column_order: context.preserve_column_order(),
        table_hash: vec![context.table.hash_key.clone()],
        table_range: context.table.range_key.clone().into_iter().collect(),
        index_hash: index
            .map(|index| vec![index.hash_key.clone()])
            .unwrap_or_default(),
        index_range: index
            .and_then(|index| index.range_key.clone())
            .into_iter()
            .collect(),
    }
}

pub struct Session {
    pub config: CliConfig,
    pub engine: RuntimeEngine,
    pub local_endpoint: Option<(String, u16)>,
    pub region: String,
    pub history: crate::history::HistoryManager,
    pub throttle: crate::throttle::TableLimits,
    pub table_disk: Option<std::sync::Arc<crate::table_cache::DiskTableCache>>,
    /// The folder dqlrs was started in, or `--dir`. Its `.dqlrs-cache` holds this session's
    /// table cache, local tables, and web results.
    pub workspace: std::path::PathBuf,
    /// Region, endpoint, and caller identity of the current connection. Set by
    /// [`Session::attach_connection_storage`].
    pub connection_key: String,
    /// True only for `dqlrs web --mcp`. Other processes can grant, but no agent
    /// shares their temp tables.
    pub serves_mcp: bool,
}

/// `--dir`, else the current directory, as an absolute path.
pub fn workspace_from_args(args: &crate::args::CliArgs) -> std::path::PathBuf {
    let dir = match &args.dir {
        Some(dir) => std::path::PathBuf::from(dir),
        None => std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    };
    dir.canonicalize().unwrap_or(dir)
}

impl Session {
    pub fn new(args: &crate::args::CliArgs) -> Result<Self, EngineError> {
        Self::build_from_args(args, true)
    }

    /// Headless worker session: same connect flags as `-c`, but skip `~/.dql_history`.
    pub fn new_for_serve(args: &crate::args::CliArgs) -> Result<Self, EngineError> {
        Self::build_from_args(args, false)
    }

    fn build_from_args(
        args: &crate::args::CliArgs,
        load_history: bool,
    ) -> Result<Self, EngineError> {
        let config = CliConfig::load();
        let mut throttle = crate::throttle::TableLimits::default();
        throttle.load(&config.throttle);
        let mut history = crate::history::HistoryManager::new();
        if load_history {
            history.try_to_load_history();
        }
        let engine = RuntimeEngine::build(
            &args.region,
            args.host.as_deref(),
            args.port,
            config.allow_select_scan,
        )?;
        let mut session = Self {
            config,
            engine,
            local_endpoint: args.host.as_ref().map(|host| (host.clone(), args.port)),
            region: args.region.clone(),
            history,
            throttle,
            table_disk: None,
            workspace: workspace_from_args(args),
            connection_key: String::new(),
            serves_mcp: false,
        };
        session.attach_connection_storage();
        Ok(session)
    }

    /// The current connection's folder in the workspace cache. Not created.
    pub fn connection_dir(&self) -> std::path::PathBuf {
        crate::workspace_cache::connection_dir(&self.workspace, &self.connection_key)
    }

    /// Point the table cache and local tables at this connection's folder in the workspace
    /// cache, `<workspace>/.dqlrs-cache/<sha256 of connection key>/`.
    ///
    /// The key is the region, the endpoint, and the caller identity. `use` and `local` call
    /// this again after they rebuild the engine, so both follow the connection; the new
    /// engine loads that connection's local tables. In-memory sessions keep their table
    /// cache and local tables in memory and write nothing to disk.
    /// Keep table definitions in memory for this process and drop the disk caches.
    fn use_memory_caches(&mut self) {
        self.table_disk = None;
        self.engine
            .set_table_cache(Some(crate::table_cache::MemoryTableCache::shared()));
        self.engine.set_local_store(None);
    }

    /// After a command: when the terminal prompt for the cache key failed during it, switch to
    /// in-memory caches, so table definitions are still kept for the rest of the run, and remove
    /// the empty folders attaching created. Returns true when it switched.
    pub fn fall_back_after_failed_unlock(&mut self) -> bool {
        if self.table_disk.is_none() || !crate::cache_seal::key_failed() {
            return false;
        }
        self.use_memory_caches();
        crate::workspace_cache::remove_if_empty(&self.workspace, &self.connection_key);
        true
    }

    pub fn attach_connection_storage(&mut self) {
        let identity = self.engine.session_identity();
        let port = self
            .local_endpoint
            .as_ref()
            .map(|(_, port)| *port)
            .unwrap_or(8000);
        self.connection_key = crate::table_cache::endpoint_key(
            &self.region,
            self.local_endpoint.as_ref().map(|(host, _)| host.as_str()),
            port,
            &identity,
        );
        if self.engine.is_memory() {
            self.table_disk = None;
            self.engine.set_table_cache(None);
            self.engine.set_local_store(None);
            return;
        }
        // No way to ask for the cache key password (MCP over stdio, --serve, the notebook, no
        // terminal, DQLRS_NO_CACHE_PROMPT): skip the disk caches. Table definitions are still
        // kept in memory for this process; nothing is written to `.dqlrs-cache`.
        if !crate::cache_seal::disk_cache_available() {
            self.use_memory_caches();
            return;
        }
        let dir = match crate::workspace_cache::ensure_connection_dir(
            &self.workspace,
            &self.connection_key,
        ) {
            Ok(dir) => dir,
            Err(err) => {
                eprintln!(
                    "{}",
                    crate::style::Style::stderr().warn(&format!("dqlrs: workspace cache: {err}"))
                );
                self.connection_dir()
            }
        };
        let endpoint = crate::table_cache::CacheEndpoint {
            region: self.region.clone(),
            host: self.local_endpoint.as_ref().map(|(host, _)| host.clone()),
            port,
            allow_select_scan: self.config.allow_select_scan,
        };
        let cache = crate::table_cache::DiskTableCache::open(&dir, endpoint);
        self.engine
            .set_table_cache(Some(cache.clone() as dql_engine::SharedTableCache));
        self.table_disk = Some(cache);
        self.engine
            .set_local_store(Some(crate::local_tables::open_store(&dir)));
    }

    /// Fetch the full table list and a definition for every table.
    ///
    /// Returns false when this session has no disk cache. The web server then
    /// loads tables on this session instead.
    pub fn start_background_load(&self) -> bool {
        self.table_disk
            .as_ref()
            .is_some_and(|cache| cache.start_load())
    }

    /// Refresh the cached list and cached definitions on a background thread.
    ///
    /// Returns false when this session has no disk cache or nothing is cached yet.
    pub fn start_background_refresh(&self) -> bool {
        self.table_disk
            .as_ref()
            .is_some_and(|cache| cache.start_refresh())
    }

    pub fn cache_refreshing(&self) -> bool {
        self.table_disk
            .as_ref()
            .is_some_and(|cache| cache.refreshing())
    }

    pub fn cache_error(&self) -> Option<String> {
        self.table_disk
            .as_ref()
            .and_then(|cache| cache.last_error())
    }

    /// Remove the saved table list and every saved definition for this connection.
    pub fn clear_table_cache(&mut self) {
        self.engine.clear_table_cache();
    }

    pub fn progress(&self) -> &dql_engine::ProgressSink {
        self.engine.progress()
    }

    pub fn cancel(&self) -> &dql_engine::CancelFlag {
        self.engine.cancel()
    }

    /// Build a session that always uses the in-memory backend (for unit tests).
    pub fn new_memory(region: &str) -> Self {
        Self::build_memory(region, true)
    }

    /// In-memory session that does not load or write `~/.dql_history`.
    pub fn new_memory_headless(region: &str) -> Self {
        Self::build_memory(region, false)
    }

    fn build_memory(region: &str, load_history: bool) -> Self {
        let config = CliConfig::load();
        let mut throttle = crate::throttle::TableLimits::default();
        throttle.load(&config.throttle);
        let mut history = crate::history::HistoryManager::new();
        if load_history {
            history.try_to_load_history();
        }
        Self {
            engine: RuntimeEngine::in_memory(config.allow_select_scan),
            config,
            local_endpoint: None,
            region: region.to_string(),
            history,
            throttle,
            table_disk: None,
            workspace: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            connection_key: format!("memory|{region}"),
            serves_mcp: false,
        }
    }

    fn note_unserved_grant(&self, result: StatementResult) -> StatementResult {
        if self.serves_mcp {
            return result;
        }
        let StatementResult::Status(message) = result else {
            return result;
        };
        let granted = message.lines().any(|line| {
            let line = line.trim();
            line.starts_with("Granted MCP read on temp table")
                || line.starts_with("Already granted MCP read on temp table")
        });
        if !granted {
            return StatementResult::Status(message);
        }
        StatementResult::Status(format!(
            "{message}\nNo agent can read it here: only `dqlrs web` with MCP on serves grants."
        ))
    }

    pub fn run_command(&mut self, command: &str, use_json: bool) -> Result<(), EngineError> {
        let result = self.run_command_inner(command, use_json);
        // A failed cache key prompt during the command: keep table definitions in memory and
        // remove the empty cache folders.
        self.fall_back_after_failed_unlock();
        result
    }

    fn run_command_inner(&mut self, command: &str, use_json: bool) -> Result<(), EngineError> {
        let mut output_config = if use_json {
            OutputConfig::for_json_command()
        } else {
            self.config.output_config()
        };
        output_config.silent = use_json;
        // Honor `opt display less` for -c / one-shot paths. JSON and non-TTY
        // stay on stdout so pipes remain pipe-friendly.
        let mut backend = if use_json || !io::IsTerminal::is_terminal(&io::stdout()) {
            DisplayMode::Stdout.backend()
        } else {
            DisplayMode::from_name(&self.config.display)
                .unwrap_or(DisplayMode::Stdout)
                .backend()
        };
        let trimmed = command.trim();
        let command_word = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches(';');
        let is_meta = crate::meta::is_meta_command(command_word);
        if is_meta {
            self.dispatch_line(trimmed, &output_config, backend.as_mut())?;
        } else {
            self.apply_rate_limit()?;
            let rich_context = self.engine.rich_context();
            if let Some(result) = self.engine.execute_fragment(trimmed)? {
                let result = crate::meta::ls::annotate_table_list(self, result);
                let result = self.note_unserved_grant(result);
                render_result(
                    &result,
                    &output_config,
                    backend.as_mut(),
                    rich_context.as_ref(),
                )
                .map_err(|err| EngineError::Runtime(err.to_string()))?;
            }
            if self.engine.partial() {
                self.apply_rate_limit()?;
                let rich_context = self.engine.rich_context();
                if let Some(result) = self.engine.execute_fragment(";")? {
                    let result = crate::meta::ls::annotate_table_list(self, result);
                    let result = self.note_unserved_grant(result);
                    render_result(
                        &result,
                        &output_config,
                        backend.as_mut(),
                        rich_context.as_ref(),
                    )
                    .map_err(|err| EngineError::Runtime(err.to_string()))?;
                }
            }
        }
        backend
            .finish()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        Ok(())
    }

    pub fn dispatch_line(
        &mut self,
        line: &str,
        output_config: &OutputConfig,
        backend: &mut dyn dql_output::DisplayBackend,
    ) -> Result<(), EngineError> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut writer = backend.writer();
        if let Some(result) = crate::meta::dispatch(self, trimmed, writer.as_mut(), false)? {
            drop(writer);
            render_result(
                &result,
                output_config,
                backend,
                self.engine.rich_context().as_ref(),
            )
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        }
        Ok(())
    }

    pub fn apply_rate_limit(&mut self) -> Result<(), EngineError> {
        let limit = if self.throttle.is_active() {
            let tables = self.engine.describe_all(false)?;
            self.throttle.get_limiter(&tables)
        } else {
            None
        };
        self.engine.set_rate_limit_option(limit);
        Ok(())
    }

    /// Execute one serve `exec` payload (DQL or meta) into a machine envelope.
    ///
    /// This is the serve-side slice of unifying `-c` / REPL / worker pipelines
    /// (`todo_unify_cli_pipelines.md`). It reuses `meta::dispatch` and
    /// `execute_fragment` (including trailing-`;` auto-close) rather than
    /// buffering `run_command` pretty-print.
    pub fn execute_for_serve(&mut self, dql: &str) -> crate::serve::protocol::ServeEnvelope {
        use crate::serve::protocol::{envelope_from_error, envelope_from_result, ServeEnvelope};

        let trimmed = dql.trim();
        if trimmed.is_empty() {
            return ServeEnvelope::success("none");
        }

        let name = first_token(trimmed);
        if is_unsupported_serve_meta(name) {
            return ServeEnvelope::err(
                "unsupported",
                format!("{name} is not available in --serve (use op shutdown to exit)"),
            );
        }

        if crate::meta::is_meta_command(name) {
            let mut buf = Vec::new();
            let dispatched = crate::meta::dispatch(self, trimmed, &mut buf, true);
            let _ = crate::meta::lifecycle::take_exit_request();
            let _ = crate::meta::lifecycle::take_history_edit_request();
            return match dispatched {
                Ok(Some(result)) => {
                    let result = crate::meta::ls::annotate_table_list(self, result);
                    let result = self.note_unserved_grant(result);
                    envelope_from_result(result, self.engine.partial())
                }
                Ok(None) => {
                    let message = String::from_utf8_lossy(&buf).trim_end().to_string();
                    if message.is_empty() {
                        ServeEnvelope::success("none")
                    } else {
                        let mut envelope = ServeEnvelope::success("text");
                        envelope.message = Some(message);
                        envelope
                    }
                }
                Err(err) => {
                    self.engine.reset_fragment();
                    envelope_from_error(err)
                }
            };
        }

        if let Err(err) = self.apply_rate_limit() {
            return envelope_from_error(err);
        }
        match self.engine.execute_fragment(trimmed) {
            Ok(Some(result)) => {
                let result = crate::meta::ls::annotate_table_list(self, result);
                let result = self.note_unserved_grant(result);
                envelope_from_result(result, self.engine.partial())
            }
            Ok(None) if self.engine.partial() => {
                if let Err(err) = self.apply_rate_limit() {
                    return envelope_from_error(err);
                }
                match self.engine.execute_fragment(";") {
                    Ok(Some(result)) => {
                        let result = crate::meta::ls::annotate_table_list(self, result);
                        let result = self.note_unserved_grant(result);
                        envelope_from_result(result, self.engine.partial())
                    }
                    Ok(None) => {
                        let mut envelope = ServeEnvelope::success("none");
                        envelope.partial = self.engine.partial();
                        envelope
                    }
                    Err(err) => {
                        self.engine.reset_fragment();
                        envelope_from_error(err)
                    }
                }
            }
            Ok(None) => ServeEnvelope::success("none"),
            Err(err) => {
                self.engine.reset_fragment();
                envelope_from_error(err)
            }
        }
    }
}

fn first_token(input: &str) -> &str {
    input
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(';')
}

fn is_unsupported_serve_meta(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "watch" | "clear" | "cls" | "c" | "exit" | "quit" | "shell"
    )
}

impl Session {
    /// Title line shown above the REPL input (region for AWS, host:port for Local).
    pub fn prompt_title(&self) -> String {
        if let Some((host, port)) = &self.local_endpoint {
            // DynamoDB Local ignores region for routing (and sharedDb/inMemory
            // ignore it for storage), so the host:port is the useful identity.
            format!("({host}:{port})")
        } else {
            self.region.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_defaults_to_remote_without_host() {
        let engine =
            RuntimeEngine::build_with_preference("us-west-1", None, 8000, false, false).unwrap();
        assert!(engine.is_remote());
        assert!(!engine.is_memory());
        assert_eq!(engine.region(), "us-west-1");
    }

    #[test]
    fn build_prefers_memory_when_requested() {
        let engine =
            RuntimeEngine::build_with_preference("us-west-1", None, 8000, false, true).unwrap();
        assert!(engine.is_memory());
        assert_eq!(engine.region(), "memory");
    }

    #[test]
    fn build_local_host_uses_remote_backend() {
        let engine =
            RuntimeEngine::build_with_preference("us-west-1", Some("localhost"), 8000, false, true)
                .unwrap();
        assert!(engine.is_remote());
        assert_eq!(engine.session_identity(), "local");
    }

    #[test]
    fn reconnect_promotes_memory_to_aws() {
        let mut engine = RuntimeEngine::in_memory(false);
        assert!(engine.is_memory());
        engine.reconnect("eu-west-1", None, false).unwrap();
        assert!(engine.is_remote());
        assert_eq!(engine.region(), "eu-west-1");
        assert_ne!(engine.session_identity(), "memory");
    }

    #[test]
    fn reconnect_switches_local_and_aws() {
        let mut engine =
            RuntimeEngine::build_with_preference("us-west-1", None, 8000, false, false).unwrap();
        engine
            .reconnect("us-west-1", Some(("localhost".to_string(), 8000)), false)
            .unwrap();
        assert!(engine.is_remote());
        assert_eq!(engine.session_identity(), "local");

        engine.reconnect("us-east-1", None, false).unwrap();
        assert!(engine.is_remote());
        assert_eq!(engine.region(), "us-east-1");
        assert_ne!(engine.session_identity(), "local");
    }

    #[test]
    fn session_new_memory_stays_offline() {
        let session = Session::new_memory("us-west-1");
        assert!(session.engine.is_memory());
        assert!(session.local_endpoint.is_none());
        assert_eq!(session.region, "us-west-1");
    }

    #[test]
    fn execute_for_serve_keeps_session_and_skips_history() {
        let mut session = Session::new_memory_headless("us-west-1");
        let created = session.execute_for_serve("CREATE TABLE t (id STRING HASH KEY);");
        assert!(created.ok, "{created:?}");
        assert_eq!(created.kind, "status");
        let scanned = session.execute_for_serve("SCAN * FROM t;");
        assert!(scanned.ok, "{scanned:?}");
        assert_eq!(scanned.kind, "items");
        assert!(session.history.entries().is_empty());
        let watch = session.execute_for_serve("watch");
        assert!(!watch.ok);
        assert_eq!(watch.error.as_ref().unwrap().code, "unsupported");
    }

    #[test]
    fn show_tables_like_and_ls_glob_refresh_true() {
        let mut session = Session::new_memory_headless("us-west-1");
        for statement in [
            "CREATE TABLE alpha_ls (id STRING HASH KEY);",
            "CREATE TABLE alpha_other (id STRING HASH KEY);",
            "CREATE TABLE beta_ls (id STRING HASH KEY);",
        ] {
            let created = session.execute_for_serve(statement);
            assert!(created.ok, "{statement}: {created:?}");
        }

        let shown = session.execute_for_serve("SHOW TABLES LIKE 'alpha%';");
        assert!(shown.ok, "{shown:?}");
        assert_eq!(shown.kind, "items");
        assert!(
            shown.message.is_none(),
            "an exact LIKE has no note: {shown:?}"
        );
        let names = shown
            .items
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["alpha_ls".to_string(), "alpha_other".to_string()]
        );

        let cached = session.execute_for_serve("ls alpha_ls;");
        assert!(cached.ok, "{cached:?}");
        let cached_text = cached.message.unwrap();
        assert!(cached_text.contains("Hash Key: id"));
        assert!(!cached_text.contains("by-n"));

        let altered = session
            .execute_for_serve("ALTER TABLE alpha_ls CREATE GLOBAL INDEX ('by-n', n NUMBER);");
        assert!(altered.ok, "{altered:?}");

        let stale = session.execute_for_serve("ls alpha_ls");
        assert!(stale.ok, "{stale:?}");
        assert!(
            !stale.message.unwrap().contains("by-n"),
            "cached ls should keep the description from before the index"
        );

        let fresh = session.execute_for_serve("ls alpha_l* refresh=True;");
        assert!(fresh.ok, "{fresh:?}");
        let fresh_text = fresh.message.unwrap();
        assert!(fresh_text.contains("by-n"), "{fresh_text}");
        assert!(fresh_text.contains("alpha_ls"));
        assert!(!fresh_text.contains("alpha_other"));
        assert!(!fresh_text.contains("beta_ls"));

        let shown_all = session.execute_for_serve("SHOW TABLES;");
        assert!(shown_all.ok, "{shown_all:?}");
        assert_eq!(shown_all.kind, "items");
        let shown_text = shown_all.message.clone().unwrap();
        assert!(shown_text.starts_with("Tables\n"), "{shown_text}");
        assert!(shown_text.contains("alpha_ls"), "{shown_text}");
        assert!(shown_text.contains("alpha_other"), "{shown_text}");
        assert!(shown_text.contains("beta_ls"), "{shown_text}");
        assert!(!shown_text.contains("Hash Key"), "{shown_text}");
        assert!(item_names(&shown_all).contains(&"alpha_ls".to_string()));

        let every = session.execute_for_serve("ls;");
        assert!(every.ok, "{every:?}");
        assert_eq!(every.kind, "schema");
        let every_text = every.message.unwrap();
        assert!(every_text.contains("Tables"), "{every_text}");
        assert!(every_text.contains("alpha_ls"), "{every_text}");
        assert!(every_text.contains("Name"), "{every_text}");

        let listed = session.execute_for_serve("ls alpha_* refresh=True");
        assert!(listed.ok, "{listed:?}");
        let listed_text = listed.message.unwrap();
        assert!(listed_text.contains("alpha_ls"));
        assert!(listed_text.contains("alpha_other"));
        assert!(!listed_text.contains("beta_ls"));
        assert!(
            !listed_text.contains("Hash Key"),
            "several matches should stay a list:\n{listed_text}"
        );
    }

    #[test]
    fn show_tables_like_falls_back_to_similar_names() {
        let mut session = Session::new_memory_headless("us-west-1");
        for statement in [
            "CREATE TABLE posts_v2 (id STRING HASH KEY);",
            "CREATE TABLE nb_posts (id STRING HASH KEY);",
            "CREATE TABLE orders (customer_id STRING HASH KEY);",
            "CREATE TABLE gamma (id STRING HASH KEY);",
        ] {
            let created = session.execute_for_serve(statement);
            assert!(created.ok, "{statement}: {created:?}");
        }

        let exact = session.execute_for_serve("SHOW TABLES LIKE 'posts_v2';");
        assert!(exact.ok, "{exact:?}");
        assert_eq!(exact.kind, "items");
        assert!(exact.message.is_none(), "{exact:?}");

        let similar = session.execute_for_serve("SHOW TABLES LIKE 'post';");
        assert!(similar.ok, "{similar:?}");
        assert_eq!(similar.kind, "items");
        let similar_text = similar.message.clone().unwrap();
        assert!(similar_text.starts_with("No exact match for \"post\", so showing similar names."));
        assert!(similar_text.contains("Tables"), "{similar_text}");
        assert!(similar_text.contains("posts_v2"), "{similar_text}");
        assert!(similar_text.contains("nb_posts"), "{similar_text}");
        assert!(!similar_text.contains("gamma"), "{similar_text}");
        let names = item_names(&similar);
        assert_eq!(names, vec!["posts_v2".to_string(), "nb_posts".to_string()]);

        let related = session.execute_for_serve("SHOW TABLES LIKE 'customer_id';");
        assert!(related.ok, "{related:?}");
        let related_text = related.message.clone().unwrap();
        assert!(related_text
            .starts_with("No exact match for \"customer_id\", so showing related keys."));
        assert!(related_text.contains("orders"), "{related_text}");
        assert!(!related_text.contains("gamma"), "{related_text}");
        assert_eq!(item_names(&related), vec!["orders".to_string()]);

        let missing = session.execute_for_serve("SHOW TABLES LIKE 'qqqxxyyzz';");
        assert!(missing.ok, "{missing:?}");
        assert!(missing.message.is_none(), "{missing:?}");
        assert!(item_names(&missing).is_empty());
    }

    fn item_names(envelope: &crate::serve::protocol::ServeEnvelope) -> Vec<String> {
        envelope
            .items
            .as_ref()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn describe_and_show_reload_while_plain_ls_stays_cached() {
        let mut session = Session::new_memory_headless("us-west-1");
        let created = session.execute_for_serve("CREATE TABLE alpha_fresh (id STRING HASH KEY);");
        assert!(created.ok, "{created:?}");

        let cached = session.execute_for_serve("ls alpha_fresh;");
        assert!(cached.ok, "{cached:?}");
        let cached_text = cached.message.unwrap();
        assert!(cached_text.contains("Read: N/A"), "{cached_text}");
        assert!(!cached_text.contains("THROUGHPUT"));

        let altered = session.execute_for_serve("ALTER TABLE alpha_fresh SET THROUGHPUT (2, 3);");
        assert!(altered.ok, "{altered:?}");

        let stale = session.execute_for_serve("ls alpha_fresh");
        assert!(stale.ok, "{stale:?}");
        let stale_text = stale.message.unwrap();
        assert!(stale_text.contains("Read: N/A"), "{stale_text}");
        assert!(!stale_text.contains("THROUGHPUT (2, 3)"), "{stale_text}");

        let described = session.execute_for_serve("DESCRIBE alpha_fresh;");
        assert!(described.ok, "{described:?}");
        assert_eq!(described.kind, "schema");
        let described_text = described.message.clone().unwrap();
        assert!(
            described_text.contains("THROUGHPUT (2, 3)"),
            "{described_text}"
        );
        assert!(described_text.contains("Read: 2"), "{described_text}");
        assert!(described_text.contains("Write: 3"), "{described_text}");

        let after_describe = session.execute_for_serve("ls alpha_fresh;");
        assert_eq!(
            after_describe.message.as_deref(),
            Some(described_text.as_str()),
            "DESCRIBE saves the description, so the next cached ls reads it"
        );

        let other = session.execute_for_serve("CREATE TABLE beta_fresh (id STRING HASH KEY);");
        assert!(other.ok, "{other:?}");
        let primed = session.execute_for_serve("ls beta_fresh;");
        assert!(primed.message.unwrap().contains("Read: N/A"));
        let altered_beta =
            session.execute_for_serve("ALTER TABLE beta_fresh SET THROUGHPUT (4, 5);");
        assert!(altered_beta.ok, "{altered_beta:?}");
        let beta_stale = session.execute_for_serve("ls beta_fresh");
        assert!(
            !beta_stale.message.unwrap().contains("THROUGHPUT (4, 5)"),
            "plain ls keeps the snapshot from before the alter"
        );

        let shown = session.execute_for_serve("SHOW TABLES;");
        assert!(shown.ok, "{shown:?}");
        let shown_text = shown.message.unwrap();
        assert!(
            shown_text.lines().any(|line| {
                line.contains("beta_fresh") && line.contains("4") && line.contains("5")
            }),
            "{shown_text}"
        );
        assert!(
            shown_text.lines().any(|line| {
                line.contains("alpha_fresh") && line.contains("2") && line.contains("3")
            }),
            "{shown_text}"
        );

        let beta_after = session.execute_for_serve("ls beta_fresh;");
        assert!(
            beta_after.message.unwrap().contains("THROUGHPUT (4, 5)"),
            "SHOW saves the reloaded descriptions for later cached reads"
        );
    }

    #[test]
    fn describe_matches_ls_when_one_table_matches() {
        let mut session = Session::new_memory_headless("us-west-1");
        for statement in [
            "CREATE TABLE alpha_desc (id STRING HASH KEY, n NUMBER RANGE KEY);",
            "CREATE TABLE alpha_other (id STRING HASH KEY);",
        ] {
            let created = session.execute_for_serve(statement);
            assert!(created.ok, "{statement}: {created:?}");
        }

        let described = session.execute_for_serve("DESCRIBE alpha_desc;");
        assert!(described.ok, "{described:?}");
        assert_eq!(described.kind, "schema");
        let described_text = described.message.clone().unwrap();
        assert!(described_text.contains("Hash Key: id (STRING)"));
        assert!(described_text.contains("Range Key: n (NUMBER)"));
        assert!(!described_text.contains("alpha_other"));

        let listed = session.execute_for_serve("ls alpha_desc;");
        assert!(listed.ok, "{listed:?}");
        assert_eq!(listed.message.as_deref(), Some(described_text.as_str()));

        let globbed = session.execute_for_serve("ls alpha_desc*");
        assert!(globbed.ok, "{globbed:?}");
        assert_eq!(
            globbed.message.as_deref(),
            Some(described_text.as_str()),
            "one glob match should print the table description"
        );

        let many = session.execute_for_serve("ls alpha_*");
        assert!(many.ok, "{many:?}");
        let many_text = many.message.unwrap();
        assert!(many_text.contains("alpha_desc"));
        assert!(many_text.contains("alpha_other"));
        assert!(!many_text.contains("Hash Key"));
        assert!(!many_text.contains("No exact match"));
    }

    #[test]
    fn ls_partial_name_shows_intelligent_matches() {
        let mut session = Session::new_memory_headless("us-west-1");
        for statement in [
            "CREATE TABLE alpha_posts (id STRING HASH KEY);",
            "CREATE TABLE beta_posts (id STRING HASH KEY);",
            "CREATE TABLE gamma (id STRING HASH KEY);",
        ] {
            let created = session.execute_for_serve(statement);
            assert!(created.ok, "{statement}: {created:?}");
        }

        let exact = session.execute_for_serve("ls alpha_posts;");
        assert!(exact.ok, "{exact:?}");
        let exact_text = exact.message.unwrap();
        assert!(exact_text.contains("Hash Key"));
        assert!(!exact_text.contains("No exact match"));

        let one = session.execute_for_serve("ls alpha_po");
        assert!(one.ok, "{one:?}");
        let one_text = one.message.unwrap();
        assert!(one_text.starts_with("No exact match for \"alpha_po\", so showing similar names."));
        assert!(one_text.contains("Name: alpha_posts"));
        assert!(one_text.contains("Hash Key"));
        assert!(!one_text.contains("beta_posts"));
        assert!(!one_text.contains("gamma"));

        let many = session.execute_for_serve("ls posts");
        assert!(many.ok, "{many:?}");
        let many_text = many.message.unwrap();
        assert!(many_text.contains("No exact match for \"posts\", so showing similar names."));
        assert!(many_text.contains("alpha_posts"));
        assert!(many_text.contains("beta_posts"));
        assert!(!many_text.contains("gamma"));
        assert!(!many_text.contains("Hash Key"));

        let missing = session.execute_for_serve("ls missing;");
        assert!(!missing.ok, "{missing:?}");

        let glob = session.execute_for_serve("ls missing*;");
        assert!(glob.ok, "{glob:?}");
        let glob_text = glob.message.unwrap_or_default();
        assert!(!glob_text.contains("not found"), "{glob_text}");
    }

    #[test]
    fn ls_typo_and_related_keys_are_intelligent_matches() {
        let mut session = Session::new_memory_headless("us-west-1");
        for statement in [
            "CREATE TABLE posts (id STRING HASH KEY);",
            "CREATE TABLE orders (order_id STRING HASH KEY);",
            "CREATE TABLE order_items (order_id STRING HASH KEY);",
            "CREATE TABLE shipments (order_id STRING HASH KEY);",
            "CREATE TABLE invoices (customer_id STRING HASH KEY);",
            "CREATE TABLE gamma (id STRING HASH KEY);",
        ] {
            let created = session.execute_for_serve(statement);
            assert!(created.ok, "{statement}: {created:?}");
        }

        let typo = session.execute_for_serve("ls psots");
        assert!(typo.ok, "{typo:?}");
        let typo_text = typo.message.unwrap();
        assert!(typo_text.starts_with("No exact match for \"psots\", so showing similar names."));
        assert!(typo_text.contains("Name: posts"));
        assert!(!typo_text.contains("gamma"));

        let related = session.execute_for_serve("ls customer_id");
        assert!(related.ok, "{related:?}");
        let related_text = related.message.unwrap();
        assert!(related_text
            .starts_with("No exact match for \"customer_id\", so showing related keys."));
        assert!(related_text.contains("invoices"));
        assert!(!related_text.contains("gamma"));
        assert!(!related_text.contains("orders"));

        let mixed = session.execute_for_serve("ls order");
        assert!(mixed.ok, "{mixed:?}");
        let mixed_text = mixed.message.unwrap();
        assert!(mixed_text.starts_with(
            "No exact match for \"order\", so showing similar names and related keys."
        ));
        assert!(mixed_text.contains("orders"));
        assert!(mixed_text.contains("order_items"));
        assert!(mixed_text.contains("shipments"));
        assert!(!mixed_text.contains("gamma"));
        assert!(!mixed_text.contains("Hash Key"));
    }

    #[test]
    fn prompt_omits_region_for_local_endpoint() {
        let mut session = Session::new_memory("us-west-1");
        session.local_endpoint = Some(("localhost".to_string(), 8000));
        assert_eq!(session.prompt_title(), "(localhost:8000)");
    }

    #[test]
    fn prompt_shows_region_for_aws() {
        let session = Session::new_memory("eu-west-1");
        assert_eq!(session.prompt_title(), "eu-west-1");
    }

    #[test]
    fn rich_context_records_table_and_index_keys() {
        use dql_models::{ProjectionType, QueryIndex, TableMeta};
        use dql_parser::parse_statement;

        let statement = parse_statement(
            "CREATE TABLE planets (id STRING HASH KEY, sk STRING RANGE KEY, name STRING);",
        )
        .unwrap();
        let table = TableMeta::from_create_statement(&statement).unwrap();
        let context = LastQueryContext {
            table,
            index: Some(QueryIndex {
                name: "by-name".to_string(),
                is_global: true,
                hash_key: "name".to_string(),
                range_key: Some("sk".to_string()),
                projection: ProjectionType::All,
                projected_attributes: None,
            }),
            explicit_projection: false,
        };
        let rich = rich_context_from_engine(&context);
        assert_eq!(rich.table_hash, vec!["id".to_string()]);
        assert_eq!(rich.table_range, vec!["sk".to_string()]);
        assert_eq!(rich.index_hash, vec!["name".to_string()]);
        assert_eq!(rich.index_range, vec!["sk".to_string()]);
        assert_eq!(
            rich.important_columns,
            vec!["id".to_string(), "sk".to_string(), "name".to_string()]
        );
    }
}
