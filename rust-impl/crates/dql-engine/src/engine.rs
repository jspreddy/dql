use crate::cancel::CancelFlag;
use crate::convert::keys_in_to_items;
use crate::file_base::FileBase;
use crate::file_io::{load_items as load_items_from_file, save_items, validate_save_path};
use crate::memory::MemoryBackend;
use crate::progress::ProgressSink;
use crate::query_context::{query_context_from_read, LastQueryContext};
use crate::table_cache::SharedTableCache;
use crate::throttle::RateLimit;
use crate::virtual_tables::{
    meta_for_saved_rows, LocalColumn, LocalDefinitionStore, TableKind, VirtualCatalog,
};
use crate::{
    help_page, BackendResponse, CapacityRecord, DynamoBackend, EngineError, Item, ReadOperation,
    ReadRequest, StatementResult, WRITE_PROGRESS_CHUNK,
};
use dql_expr::{
    merge_rendered_placeholders, project_selection, render_condition, render_projection,
    render_update, resolve_timestamp, shift_rendered_expression, DynamoValue, RenderedExpression,
};
use dql_models::{plan_read, Operation, PlanError, PlanInput, QueryPlan, ReadKind, TableMeta};
use dql_parser::{
    parse_script, CompareOp, Condition, ConditionOperand, Cte, EquiJoin, InsertForm, OrderBy,
    QueryOptions, Selection, Statement, ThrottleConfig, UpdateExpr, Value,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Engine<B: DynamoBackend> {
    backend: B,
    explain: bool,
    explain_log: Vec<String>,
    analyzing: bool,
    consumed_capacities: Vec<CapacityRecord>,
    statement_capacity: Vec<CapacityRecord>,
    allow_select_scan: bool,
    rate_limit: Option<RateLimit>,
    pub cached_descriptions: HashMap<String, TableMeta>,
    disk: Option<SharedTableCache>,
    cached_names: Option<Vec<String>>,
    names_saved_at_ms: Option<u64>,
    seen_generation: u64,
    names_were_cached: bool,
    last_read_from_cache: bool,
    last_query_context: Option<LastQueryContext>,
    progress: ProgressSink,
    cancel: CancelFlag,
    virtual_tables: VirtualCatalog,
    /// Rows from `WITH` names. Each `WITH` pushes one backend and pops it when
    /// that statement finishes. These names are not temp tables and are not listed.
    query_scopes: Vec<MemoryBackend>,
    local_store: Option<Arc<dyn LocalDefinitionStore>>,
    file_base: FileBase,
}

impl<B: DynamoBackend> Engine<B> {
    pub fn new(mut backend: B) -> Self {
        let progress = ProgressSink::default();
        let cancel = CancelFlag::default();
        backend.set_progress_sink(progress.clone());
        backend.set_cancel_flag(cancel.clone());
        Self {
            backend,
            explain: false,
            explain_log: Vec::new(),
            analyzing: false,
            consumed_capacities: Vec::new(),
            statement_capacity: Vec::new(),
            allow_select_scan: false,
            rate_limit: None,
            cached_descriptions: HashMap::new(),
            disk: None,
            cached_names: None,
            names_saved_at_ms: None,
            seen_generation: 0,
            names_were_cached: false,
            last_read_from_cache: false,
            last_query_context: None,
            progress,
            cancel,
            virtual_tables: VirtualCatalog::default(),
            query_scopes: Vec::new(),
            local_store: None,
            file_base: FileBase::default(),
        }
    }

    /// Load encrypted local-table definitions and read their files.
    /// Set where SAVE, LOAD, and local-table paths resolve. See [`FileBase`].
    pub fn set_file_base(&mut self, file_base: FileBase) {
        self.file_base = file_base;
    }

    pub fn set_local_store(&mut self, store: Option<Arc<dyn LocalDefinitionStore>>) {
        let definitions = store.as_ref().map(|store| store.load()).unwrap_or_default();
        self.local_store = store;
        let mut loaded = false;
        for definition in definitions {
            match self.virtual_tables.restore(definition) {
                Ok(()) => loaded = true,
                Err(err) => eprintln!("dqlrs: {err}"),
            }
        }
        if loaded {
            self.persist_locals();
        }
    }

    fn persist_locals(&self) {
        if let Some(store) = &self.local_store {
            store.save(&self.virtual_tables.local_definitions());
        }
    }

    pub fn set_rate_limit(&mut self, read_per_second: f64, write_per_second: f64) {
        self.rate_limit = Some(RateLimit::new(read_per_second, write_per_second));
    }

    pub fn clear_rate_limit(&mut self) {
        self.rate_limit = None;
    }

    pub fn set_rate_limit_option(&mut self, limit: Option<RateLimit>) {
        self.rate_limit = limit;
    }

    pub fn set_table_cache(&mut self, cache: Option<SharedTableCache>) {
        self.disk = cache;
        self.cached_names = None;
        self.names_saved_at_ms = None;
        self.seen_generation = 0;
        self.cached_descriptions.clear();
    }

    pub fn table_cache(&self) -> Option<&SharedTableCache> {
        self.disk.as_ref()
    }

    /// Drop the saved table list and every saved definition.
    pub fn clear_table_cache(&mut self) {
        if let Some(disk) = &self.disk {
            disk.clear();
            self.seen_generation = disk.generation();
        }
        self.cached_names = None;
        self.names_saved_at_ms = None;
        self.names_were_cached = false;
        self.last_read_from_cache = false;
        self.cached_descriptions.clear();
    }

    pub fn list_tables(&self) -> Result<Vec<String>, EngineError> {
        let mut names = self.backend.list_tables()?;
        self.merge_virtual_names(&mut names);
        Ok(names)
    }

    /// Names from memory, then disk, then the backend.
    ///
    /// `refresh` skips memory and disk and stores the backend list.
    pub fn cached_table_names(&mut self, refresh: bool) -> Result<Vec<String>, EngineError> {
        self.note_disk_generation();
        if !refresh {
            if let Some(names) = &self.cached_names {
                self.names_were_cached = true;
                return Ok(names.clone());
            }
            if let Some(disk) = &self.disk {
                if let Some(cached) = disk.get_names() {
                    self.cached_names = Some(cached.names.clone());
                    self.names_saved_at_ms = Some(cached.saved_at_ms);
                    self.names_were_cached = true;
                    return Ok(cached.names);
                }
            }
        }
        let names = self.backend.list_tables()?;
        self.remember_names(&names);
        self.names_were_cached = false;
        Ok(names)
    }

    pub fn names_from_cache(&self) -> bool {
        self.names_were_cached
    }

    pub fn names_saved_at_ms(&self) -> Option<u64> {
        self.names_saved_at_ms
    }

    /// Definition already in memory or on disk. Does not call the backend.
    /// The definition dqlrs already holds for `table`, without describing it.
    ///
    /// Local and temp tables come from their in-memory definition (a local table's file is
    /// not re-read). DynamoDB tables come from the description cache in memory or on disk.
    pub fn cached_definition(&mut self, table: &str) -> Option<TableMeta> {
        if let Some(meta) = self.virtual_tables.meta(table) {
            return Some(meta);
        }
        self.note_disk_generation();
        if let Some(meta) = self.cached_descriptions.get(table) {
            return Some(meta.clone());
        }
        let disk = self.disk.clone();
        if let Some(disk) = disk {
            if let Some(cached) = disk.get_definition(table) {
                self.cached_descriptions
                    .insert(table.to_string(), cached.meta.clone());
                return Some(cached.meta);
            }
        }
        None
    }

    /// Re-fetch definitions that are already cached. Does not describe anything else.
    pub fn refresh_cached_definitions(&mut self) -> Result<usize, EngineError> {
        self.note_disk_generation();
        let mut names: Vec<String> = self.cached_descriptions.keys().cloned().collect();
        if let Some(disk) = &self.disk {
            for name in disk.definition_names() {
                if !names.iter().any(|existing| existing == &name) {
                    names.push(name);
                }
            }
        }
        names.sort();
        let count = names.len();
        for name in names {
            match self.describe(&name, true)? {
                Some(_) => {}
                None => self.forget_definition(&name),
            }
        }
        Ok(count)
    }

    pub fn describe(
        &mut self,
        table: &str,
        refresh: bool,
    ) -> Result<Option<TableMeta>, EngineError> {
        if let Some(meta) = self.query_meta(table) {
            self.last_read_from_cache = false;
            return Ok(Some(meta));
        }
        if self.virtual_tables.contains(table) {
            self.virtual_tables.reload_local(table)?;
            self.last_read_from_cache = false;
            return Ok(self.virtual_tables.meta(table));
        }
        if !refresh {
            if let Some(meta) = self.cached_definition(table) {
                self.last_read_from_cache = true;
                return Ok(Some(meta));
            }
        }
        // A name DynamoDB cannot store is not a table. Asking DescribeTable
        // raises ValidationException, and Local and AWS word that differently.
        if !dynamodb_name_allowed(table) {
            self.last_read_from_cache = false;
            return Ok(None);
        }
        let desc = self.backend.describe_table(table)?;
        if let Some(meta) = desc {
            self.store_definition(&meta);
            self.last_read_from_cache = false;
            Ok(Some(meta))
        } else {
            self.last_read_from_cache = false;
            Ok(None)
        }
    }

    pub fn last_read_from_cache(&self) -> bool {
        self.last_read_from_cache
    }

    fn note_disk_generation(&mut self) {
        let Some(disk) = self.disk.clone() else {
            return;
        };
        let generation = disk.generation();
        if generation != self.seen_generation {
            self.cached_descriptions.clear();
            self.cached_names = None;
            self.names_saved_at_ms = None;
            self.seen_generation = generation;
        }
    }

    fn remember_names(&mut self, names: &[String]) {
        self.cached_names = Some(names.to_vec());
        if let Some(disk) = &self.disk {
            self.names_saved_at_ms = Some(disk.put_names(names));
            self.seen_generation = disk.generation();
        } else {
            self.names_saved_at_ms = Some(now_ms());
        }
    }

    fn remember_created_name(&mut self, name: &str) {
        self.note_disk_generation();
        if self.cached_names.is_none() {
            if let Some(disk) = &self.disk {
                if let Some(cached) = disk.get_names() {
                    self.cached_names = Some(cached.names);
                    self.names_saved_at_ms = Some(cached.saved_at_ms);
                }
            }
        }
        let Some(names) = self.cached_names.clone() else {
            return;
        };
        if names.iter().any(|existing| existing == name) {
            return;
        }
        let mut names = names;
        names.push(name.to_string());
        names.sort();
        self.remember_names(&names);
    }

    fn forget_name(&mut self, name: &str) {
        self.note_disk_generation();
        if self.cached_names.is_none() {
            if let Some(disk) = &self.disk {
                if let Some(cached) = disk.get_names() {
                    self.cached_names = Some(cached.names);
                    self.names_saved_at_ms = Some(cached.saved_at_ms);
                }
            }
        }
        let Some(names) = self.cached_names.clone() else {
            return;
        };
        let names: Vec<String> = names
            .into_iter()
            .filter(|existing| existing != name)
            .collect();
        self.remember_names(&names);
    }

    fn store_definition(&mut self, meta: &TableMeta) {
        self.cached_descriptions
            .insert(meta.name.clone(), meta.clone());
        if let Some(disk) = &self.disk {
            disk.put_definition(meta);
            self.seen_generation = disk.generation();
        }
    }

    fn forget_definition(&mut self, name: &str) {
        self.cached_descriptions.remove(name);
        if let Some(disk) = &self.disk {
            disk.remove_definition(name);
            self.seen_generation = disk.generation();
        }
    }

    pub fn describe_all(&mut self, refresh: bool) -> Result<Vec<TableMeta>, EngineError> {
        let tables = self.backend.list_tables()?;
        let mut descs = Vec::new();
        for table in tables {
            if let Some(meta) = self.describe(&table, refresh)? {
                descs.push(meta);
            }
        }
        Ok(descs)
    }

    /// About how many items `table` holds, or None when it can't be told. See
    /// [`DynamoBackend::table_item_estimate`].
    pub fn table_item_estimate(&self, table: &str, index: Option<&str>) -> Option<u64> {
        if let Some(scope) = self.query_scope(table) {
            return scope.table_item_estimate(table, index);
        }
        if self.virtual_tables.contains(table) {
            return Some(self.virtual_tables.item_count(table) as u64);
        }
        self.backend.table_item_estimate(table, index)
    }

    pub fn table_item_count(&self, table: &str) -> usize {
        if let Some(scope) = self.query_scope(table) {
            return scope.table_item_count(table);
        }
        if self.virtual_tables.contains(table) {
            return self.virtual_tables.item_count(table);
        }
        self.backend.table_item_count(table)
    }

    fn merge_virtual_names(&self, names: &mut Vec<String>) {
        for name in self.virtual_tables.names() {
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
        names.sort();
        names.dedup();
    }

    fn merged_names(&mut self, refresh: bool) -> Result<Vec<String>, EngineError> {
        let mut names = self.cached_table_names(refresh)?;
        self.merge_virtual_names(&mut names);
        Ok(names)
    }

    fn lookup_meta(&self, table: &str) -> Result<TableMeta, EngineError> {
        if let Some(meta) = self.query_meta(table) {
            return Ok(meta);
        }
        if let Some(meta) = self.virtual_tables.meta(table) {
            return Ok(meta);
        }
        self.backend
            .describe_table(table)?
            .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))
    }

    fn table_exists(&self, name: &str) -> Result<bool, EngineError> {
        if self.virtual_tables.contains(name) {
            return Ok(true);
        }
        // A WITH name or temp table never becomes a DynamoDB table. A name
        // DynamoDB cannot store (shorter than 3 characters, longer than 255,
        // or outside [A-Za-z0-9_.-]) is not an existing table. Check that
        // before DescribeTable: Local and AWS reject it with different text.
        if !dynamodb_name_allowed(name) {
            return Ok(false);
        }
        match self.backend.describe_table(name) {
            Ok(found) => Ok(found.is_some()),
            Err(err) if dynamodb_rejects_table_name(&err) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn refresh_listed(&mut self, name: &str) {
        let before = self.virtual_tables.column_signature(name);
        if self.virtual_tables.reload_local(name).is_ok()
            && self.virtual_tables.column_signature(name) != before
        {
            self.persist_locals();
        }
    }

    /// `dynamodb`, `local`, or `temp` for one table. Does not list the catalog.
    pub fn table_kind_name(&self, name: &str) -> &'static str {
        self.row_kind(name).0.as_str()
    }

    pub fn temp_table_granted(&self, name: &str) -> bool {
        self.virtual_tables.is_granted(name)
    }

    pub fn granted_tables(&self) -> Vec<crate::virtual_tables::GrantInfo> {
        self.virtual_tables.granted()
    }

    pub fn read_granted_table(
        &self,
        name: &str,
        limit: usize,
        offset: usize,
        attributes: Option<&[String]>,
    ) -> Result<crate::virtual_tables::GrantedPage, EngineError> {
        self.virtual_tables
            .read_granted(name, limit, offset, attributes)
    }

    /// One page of a temp table that has not been granted yet.
    pub fn temp_table_page(
        &self,
        name: &str,
        offset: usize,
        limit: usize,
    ) -> Option<(Vec<Item>, usize)> {
        self.virtual_tables.page_temp(name, offset, limit)
    }

    pub fn is_temp_table(&self, name: &str) -> bool {
        self.virtual_tables.kind(name) == Some(crate::virtual_tables::TableKind::Temp)
    }

    /// Names of the local and temp tables held in this process. Does not call the backend.
    pub fn virtual_table_names(&self) -> Vec<String> {
        self.virtual_tables.names()
    }

    /// `CREATE LOCALTABLE … AS '…'` or `CREATE TEMPTABLE … AS (…)` for a local or temp
    /// table, and its kind (`local` or `temp`). `None` for a DynamoDB table.
    pub fn virtual_schema_line(&self, name: &str) -> Option<(&'static str, String)> {
        let kind = self.virtual_tables.kind(name)?;
        let line = self.virtual_tables.schema_line(name)?;
        Some((kind.as_str(), line))
    }

    fn row_kind(&self, name: &str) -> (TableKind, Option<String>) {
        match self.virtual_tables.kind(name) {
            Some(kind) => (kind, self.virtual_tables.schema_line(name)),
            None => (TableKind::DynamoDb, None),
        }
    }

    fn present_description(&self, table: &str, meta: &TableMeta, items: usize) -> String {
        let text = crate::format_table_description(meta, items, 0);
        match self.virtual_tables.kind(table) {
            Some(kind) => decorate_description(
                text,
                kind,
                &self.virtual_tables.schema_line(table).unwrap_or_default(),
            ),
            None => text,
        }
    }

    pub fn with_allow_select_scan(mut self, allow_select_scan: bool) -> Self {
        self.allow_select_scan = allow_select_scan;
        self
    }

    pub fn set_allow_select_scan(&mut self, allow_select_scan: bool) {
        self.allow_select_scan = allow_select_scan;
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn last_query_context(&self) -> Option<&LastQueryContext> {
        self.last_query_context.as_ref()
    }

    pub fn progress(&self) -> &ProgressSink {
        &self.progress
    }

    pub fn cancel(&self) -> &CancelFlag {
        &self.cancel
    }

    fn report_progress(&self, done: u64, total: Option<u64>, phase: &str) {
        self.progress.report(done, total, phase);
    }

    fn write_items(
        &mut self,
        table: &str,
        items: Vec<Item>,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let total = items.len();
        self.report_progress(0, Some(total as u64), "write");
        if items.is_empty() {
            return Ok(BackendResponse {
                output: 0,
                capacity: None,
                count: None,
                updated_items: None,
            });
        }
        let mut written = 0usize;
        let mut last_capacity = None;
        for chunk in items.chunks(WRITE_PROGRESS_CHUNK) {
            self.cancel.check()?;
            let response = if self.virtual_tables.contains(table) {
                self.virtual_tables.batch_write(table, chunk.to_vec())?
            } else {
                self.backend.batch_write(table, chunk.to_vec())?
            };
            written += response.output;
            if let Some(capacity) = response.capacity {
                self.capture_capacity(Some(capacity.clone()))?;
                last_capacity = Some(capacity);
            }
            self.report_progress(written as u64, Some(total as u64), "write");
        }
        Ok(BackendResponse {
            output: written,
            capacity: last_capacity,
            count: None,
            updated_items: None,
        })
    }

    fn delete_key_chunks(
        &mut self,
        table: &str,
        keys: &[Item],
        condition: Option<&Condition>,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let total = keys.len();
        self.report_progress(0, Some(total as u64), "write");
        if keys.is_empty() {
            return Ok(BackendResponse {
                output: 0,
                capacity: None,
                count: None,
                updated_items: None,
            });
        }
        let mut deleted = 0usize;
        let mut last_capacity = None;
        for chunk in keys.chunks(WRITE_PROGRESS_CHUNK) {
            self.cancel.check()?;
            let response = if self.virtual_tables.contains(table) {
                self.virtual_tables
                    .delete_by_keys(table, chunk, condition)?
            } else {
                self.backend.delete_by_keys(table, chunk, condition)?
            };
            deleted += response.output;
            if let Some(capacity) = response.capacity {
                self.capture_capacity(Some(capacity.clone()))?;
                last_capacity = Some(capacity);
            }
            self.report_progress(deleted as u64, Some(total as u64), "write");
        }
        Ok(BackendResponse {
            output: deleted,
            capacity: last_capacity,
            count: None,
            updated_items: None,
        })
    }

    fn update_key_chunks(
        &mut self,
        table: &str,
        keys: &[Item],
        update: &UpdateExpr,
        condition: Option<&Condition>,
        return_items: bool,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let total = keys.len();
        self.report_progress(0, Some(total as u64), "write");
        if keys.is_empty() {
            return Ok(BackendResponse {
                output: 0,
                capacity: None,
                count: None,
                updated_items: None,
            });
        }
        let mut updated = 0usize;
        let mut last_capacity = None;
        let mut updated_items = Vec::new();
        for chunk in keys.chunks(WRITE_PROGRESS_CHUNK) {
            self.cancel.check()?;
            let response = if self.virtual_tables.contains(table) {
                self.virtual_tables
                    .update_by_keys(table, chunk, update, condition, return_items)?
            } else {
                self.backend
                    .update_by_keys(table, chunk, update, condition, return_items)?
            };
            updated += response.output;
            if let Some(items) = response.updated_items {
                updated_items.extend(items);
            }
            if let Some(capacity) = response.capacity {
                self.capture_capacity(Some(capacity.clone()))?;
                last_capacity = Some(capacity);
            }
            self.report_progress(updated as u64, Some(total as u64), "write");
        }
        Ok(BackendResponse {
            output: updated,
            capacity: last_capacity,
            count: None,
            updated_items: if return_items {
                Some(updated_items)
            } else {
                None
            },
        })
    }

    pub fn execute(&mut self, input: &str) -> Result<StatementResult, EngineError> {
        let statements = parse_script(input)?;
        let mut last = StatementResult::None;
        self.consumed_capacities.clear();
        for statement in &statements {
            self.cancel.check()?;
            last = self.run(statement)?;
        }
        Ok(last)
    }

    pub fn run(&mut self, statement: &Statement) -> Result<StatementResult, EngineError> {
        self.statement_capacity.clear();
        self.cancel.check()?;
        match statement {
            Statement::CreateTable { if_not_exists, .. } => {
                self.create_table(statement, *if_not_exists)
            }
            Statement::CreateLocalTable {
                if_not_exists,
                name,
                path,
            } => self.create_local_table(*if_not_exists, name, path),
            Statement::CreateTempTable {
                if_not_exists,
                name,
                query_text,
                query,
            } => self.create_temp_table(*if_not_exists, name, query_text, query),
            Statement::DropTable { if_exists, name } => self.drop_table(*if_exists, name),
            Statement::DropLocalTable { if_exists, name } => {
                self.drop_virtual(*if_exists, name, TableKind::Local)
            }
            Statement::DropTempTable { if_exists, name } => {
                self.drop_virtual(*if_exists, name, TableKind::Temp)
            }
            Statement::Insert {
                table,
                form,
                throttle,
            } => {
                self.apply_throttle_config(throttle.as_ref());
                self.insert(table, form)
            }
            Statement::Delete {
                table,
                condition,
                options,
            } => {
                self.apply_throttle_config(options.throttle.as_ref());
                self.delete(table, condition.as_ref(), options)
            }
            Statement::Update {
                table,
                update,
                condition,
                options,
                returns,
                ..
            } => {
                self.apply_throttle_config(options.throttle.as_ref());
                self.update(
                    table,
                    update,
                    condition.as_ref(),
                    options,
                    returns.as_deref(),
                )
            }
            Statement::Scan {
                table,
                selection,
                condition,
                options,
                joins,
            } => {
                self.apply_throttle_config(options.throttle.as_ref());
                if joins.is_empty() {
                    self.scan(table, selection, condition.as_ref(), options)
                } else {
                    self.join_reads(table, selection, condition.as_ref(), options, joins)
                }
            }
            Statement::Select {
                table,
                selection,
                condition,
                options,
                joins,
            } => {
                self.apply_throttle_config(options.throttle.as_ref());
                if joins.is_empty() {
                    self.select(table, selection, condition.as_ref(), options)
                } else {
                    self.join_reads(table, selection, condition.as_ref(), options, joins)
                }
            }
            Statement::With { ctes, body } => self.run_with(ctes, body),
            Statement::AlterTable { table, action } => self.alter_table(table, action),
            Statement::DumpSchema { tables } => self.dump_schema(tables.as_deref()),
            Statement::ShowTables { like } => self.show_tables(like.as_deref()),
            Statement::Grant { tables } => self.grant_mcp_read(tables),
            Statement::Revoke { tables } => self.revoke_mcp_read(tables.as_deref()),
            Statement::ShowMcpGrants => self.show_mcp_grants(),
            Statement::Describe { table } => self.describe_statement(table),
            Statement::Ls {
                pattern,
                refresh,
                background,
                metrics,
            } => {
                let report = self.ls_report(pattern.as_deref(), *refresh, *background, *metrics)?;
                Ok(StatementResult::Schema(report.message()))
            }
            Statement::Load { file, table } => self.load(file, table),
            Statement::Explain(inner) => self.explain(inner),
            Statement::Analyze(inner) => self.analyze(inner),
            Statement::Help { topic } => help_page(topic.as_deref())
                .map(StatementResult::Help)
                .map_err(EngineError::Runtime),
        }
    }

    pub fn table_names(&self) -> Result<Vec<String>, EngineError> {
        self.backend.list_tables()
    }

    pub fn consumed_capacities(&self) -> &[CapacityRecord] {
        &self.consumed_capacities
    }

    /// Capacity captured for the statement that just ran.
    pub fn statement_capacity(&self) -> &[CapacityRecord] {
        &self.statement_capacity
    }

    fn create_table(
        &mut self,
        statement: &Statement,
        if_not_exists: bool,
    ) -> Result<StatementResult, EngineError> {
        let meta = TableMeta::from_create_statement(statement)
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        if self.virtual_tables.contains(&meta.name) {
            return Err(EngineError::Runtime(format!(
                "Table '{}' already exists",
                meta.name
            )));
        }
        self.record("create_table", &meta.name);
        let response = self.backend.create_table(meta.clone(), if_not_exists)?;
        self.capture_capacity(response.capacity)?;
        self.store_definition(&meta);
        self.remember_created_name(&meta.name);
        Ok(StatementResult::Status(response.output))
    }

    fn create_local_table(
        &mut self,
        if_not_exists: bool,
        name: &str,
        path: &str,
    ) -> Result<StatementResult, EngineError> {
        self.record("create_table", name);
        let taken = self.table_exists(name)?;
        let path = self.file_base.resolve(path).map_err(EngineError::Runtime)?;
        let message = self
            .virtual_tables
            .create_local(name, &path, if_not_exists, taken)?;
        self.persist_locals();
        Ok(StatementResult::Status(message))
    }

    fn create_temp_table(
        &mut self,
        if_not_exists: bool,
        name: &str,
        query_text: &str,
        query: &Statement,
    ) -> Result<StatementResult, EngineError> {
        self.record("create_table", name);
        let taken = self.table_exists(name)?;
        if taken && if_not_exists {
            return Ok(StatementResult::Status(format!(
                "Table '{name}' already exists"
            )));
        }
        let preferred = self.temp_source_columns(query)?;
        let result = self.run(query)?;
        let items = match result {
            StatementResult::Items(items) => items,
            StatementResult::ItemsWithNote { items, .. } => items,
            _ => {
                return Err(EngineError::Runtime(
                    "CREATE TEMPTABLE requires a SELECT or SCAN that returns rows".to_string(),
                ))
            }
        };
        let message = self.virtual_tables.create_temp(
            name,
            query_text,
            items,
            &preferred,
            if_not_exists,
            taken,
        )?;
        Ok(StatementResult::Status(message))
    }

    /// Run each CTE once, keep the rows for this statement, then drop that memory.
    ///
    /// The names are not registered as temp tables, so they are not listed and
    /// they do not publish a catalog change.
    fn run_with(&mut self, ctes: &[Cte], body: &Statement) -> Result<StatementResult, EngineError> {
        self.query_scopes.push(MemoryBackend::new());
        let result = (|| {
            for cte in ctes {
                if self
                    .query_scopes
                    .last()
                    .is_some_and(|scope| scope_has(scope, &cte.name))
                {
                    return Err(EngineError::Runtime(format!(
                        "WITH name '{}' is used more than once",
                        cte.name
                    )));
                }
                if self
                    .query_scopes
                    .iter()
                    .rev()
                    .skip(1)
                    .any(|scope| scope_has(scope, &cte.name))
                    || self.table_exists(&cte.name)?
                {
                    return Err(EngineError::Runtime(format!(
                        "Table '{}' already exists",
                        cte.name
                    )));
                }
                self.store_cte(&cte.name, &cte.query)?;
            }
            self.run(body)
        })();
        self.query_scopes.pop();
        result
    }

    /// Save one CTE's rows in the current query scope. Does not register a table.
    fn store_cte(&mut self, name: &str, query: &Statement) -> Result<(), EngineError> {
        let preferred = self.temp_source_columns(query)?;
        let result = self.run(query)?;
        let items = match result {
            StatementResult::Items(items) => items,
            StatementResult::ItemsWithNote { items, .. } => items,
            _ => {
                return Err(EngineError::Runtime(
                    "WITH requires a SELECT or SCAN that returns rows".to_string(),
                ))
            }
        };
        let meta = meta_for_saved_rows(name, &preferred, &items)?;
        let scope = self
            .query_scopes
            .last_mut()
            .expect("WITH scope is pushed before its queries run");
        scope.create_table(meta, false)?;
        if !items.is_empty() {
            scope.batch_write(name, items)?;
        }
        Ok(())
    }

    fn query_scope(&self, table: &str) -> Option<&MemoryBackend> {
        self.query_scopes
            .iter()
            .rev()
            .find(|scope| scope_has(scope, table))
    }

    fn query_meta(&self, table: &str) -> Option<TableMeta> {
        self.query_scope(table)
            .and_then(|scope| scope.describe_table(table).ok().flatten())
    }

    /// Inner equijoins of tables already in memory. Each side is scanned once.
    fn join_reads(
        &mut self,
        table: &str,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
        joins: &[EquiJoin],
    ) -> Result<StatementResult, EngineError> {
        self.ensure_save_path(options)?;
        if matches!(selection, Selection::CountAll) {
            return Err(EngineError::Runtime(
                "JOIN does not support COUNT(*)".to_string(),
            ));
        }
        if options.keys_in.is_some() || options.using_index.is_some() {
            return Err(EngineError::Runtime(
                "JOIN reads in-memory rows and does not use KEYS IN or USING".to_string(),
            ));
        }
        self.require_memory_table(table)?;
        for join in joins {
            self.require_memory_table(&join.table)?;
        }
        let mut fetch_options = options.clone();
        fetch_options.save_file = None;
        fetch_options.save_create_parents = false;
        let left = self.scan(table, &Selection::All, condition, &fetch_options)?;
        let mut merged = statement_items(left)?;
        for join in joins {
            let right = self.scan(&join.table, &Selection::All, None, &QueryOptions::default())?;
            merged = merge_equijoin(
                merged,
                statement_items(right)?,
                join.left_table.as_deref(),
                &join.left_attr,
                &join.right_attr,
                &join.table,
            );
        }
        apply_projection(&mut merged, selection);
        self.maybe_save(options, StatementResult::Items(merged))
    }

    fn require_memory_table(&self, name: &str) -> Result<(), EngineError> {
        if self.query_meta(name).is_some() {
            return Ok(());
        }
        match self.virtual_tables.kind(name) {
            Some(TableKind::Temp) | Some(TableKind::Local) => Ok(()),
            _ => Err(EngineError::Runtime(format!(
                "JOIN reads '{name}' from memory. Load it with CREATE TEMPTABLE or a WITH clause first."
            ))),
        }
    }

    fn temp_source_columns(&mut self, query: &Statement) -> Result<Vec<LocalColumn>, EngineError> {
        let (table, selection) = match query {
            Statement::Select {
                table, selection, ..
            }
            | Statement::Scan {
                table, selection, ..
            } => (table.as_str(), selection),
            // The body names are WITH names, and they are not stored yet.
            // Describing one asks DynamoDB, rejects a short name, or copies a
            // cached table. The rows decide the columns after the query runs.
            Statement::With { .. } => return Ok(Vec::new()),
            _ => {
                return Err(EngineError::Runtime(
                    "CREATE TEMPTABLE requires SELECT or SCAN".to_string(),
                ))
            }
        };
        if matches!(selection, dql_parser::Selection::CountAll) {
            return Err(EngineError::Runtime(
                "CREATE TEMPTABLE cannot store COUNT(*)".to_string(),
            ));
        }
        let Some(meta) = self.describe(table, false)? else {
            return Ok(Vec::new());
        };
        let mut columns = crate::virtual_tables::columns_from_meta(&meta);
        if let dql_parser::Selection::Items(items) = selection {
            let wanted: Vec<String> = items
                .iter()
                .map(|item| {
                    item.alias
                        .clone()
                        .unwrap_or_else(|| item.expression.clone())
                })
                .collect();
            columns.retain(|column| wanted.iter().any(|name| name == &column.name));
            for name in wanted {
                if !columns.iter().any(|column| column.name == name) {
                    columns.push(LocalColumn {
                        name,
                        data_type: "STRING".to_string(),
                        key: String::new(),
                    });
                }
            }
        }
        Ok(columns)
    }

    /// Forget every local table definition and save the empty list. The files stay on disk.
    /// Temp tables are not touched. Returns the names that were dropped, sorted.
    pub fn clear_local_tables(&mut self) -> Result<Vec<String>, EngineError> {
        let names: Vec<String> = self
            .virtual_tables
            .names()
            .into_iter()
            .filter(|name| self.virtual_tables.kind(name) == Some(TableKind::Local))
            .collect();
        for name in &names {
            self.virtual_tables
                .drop_kind(name, TableKind::Local, true)?;
        }
        self.persist_locals();
        Ok(names)
    }

    fn drop_virtual(
        &mut self,
        if_exists: bool,
        name: &str,
        kind: TableKind,
    ) -> Result<StatementResult, EngineError> {
        self.record("delete_table", name);
        let message = self.virtual_tables.drop_kind(name, kind, if_exists)?;
        if kind == TableKind::Local {
            self.persist_locals();
        }
        Ok(StatementResult::Status(message))
    }

    fn drop_table(&mut self, if_exists: bool, name: &str) -> Result<StatementResult, EngineError> {
        if let Some(kind) = self.virtual_tables.kind(name) {
            return Err(EngineError::Runtime(format!(
                "'{name}' is a {}; use DROP {}",
                kind.label(),
                kind.label()
            )));
        }
        self.record("delete_table", name);
        let response = self.backend.delete_table(name, if_exists)?;
        self.capture_capacity(response.capacity)?;
        self.forget_definition(name);
        self.forget_name(name);
        Ok(StatementResult::Status(response.output))
    }

    fn insert(&mut self, table: &str, form: &InsertForm) -> Result<StatementResult, EngineError> {
        self.record("batch_write_item", table);
        let (columns, rows) = match form {
            InsertForm::Values { columns, rows } => (columns.as_slice(), rows.as_slice()),
            InsertForm::Keyword { rows } => {
                return self.insert_keyword_rows(table, rows);
            }
        };
        let mut items = Vec::new();
        for row in rows {
            if row.len() != columns.len() {
                return Err(EngineError::Runtime(format!(
                    "Values '{row:?}' do not match attributes '{columns:?}'"
                )));
            }
            let mut item = Item::new();
            for (column, value) in columns.iter().zip(row.iter()) {
                item.insert(column.clone(), normalize_insert_value(value.clone()));
            }
            items.push(item);
        }
        let response = self.write_items(table, items)?;
        Ok(StatementResult::Affected(response.output))
    }

    fn insert_keyword_rows(
        &mut self,
        table: &str,
        rows: &[Vec<(String, Value)>],
    ) -> Result<StatementResult, EngineError> {
        let mut items = Vec::new();
        for row in rows {
            let mut item = Item::new();
            for (column, value) in row {
                item.insert(column.clone(), normalize_insert_value(value.clone()));
            }
            items.push(item);
        }
        let response = self.write_items(table, items)?;
        Ok(StatementResult::Affected(response.output))
    }

    fn delete(
        &mut self,
        table: &str,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        if let Some(keys_in) = &options.keys_in {
            validate_mutation_keys_in(options)?;
            let keys = self.keys_in_items(table, keys_in)?;
            self.record_with_kwargs(
                "delete_item",
                table,
                &explain_kwargs_for_mutation(None, condition),
            );
            let response = self.delete_key_chunks(table, &keys, condition)?;
            return Ok(StatementResult::Affected(response.output));
        }
        let plan = if condition.is_some() || options.using_index.is_some() {
            Some(self.plan_read_operation(
                table,
                ReadKind::Scan,
                &Selection::All,
                condition,
                options,
            )?)
        } else {
            None
        };
        if let Some(plan) = &plan {
            self.record_planned_read(table, plan, condition, &Selection::All, options);
        } else if condition.is_some() {
            self.record("query", table);
        } else {
            self.record("scan", table);
        }
        self.record_with_kwargs(
            "delete_item",
            table,
            &explain_kwargs_for_mutation(None, condition),
        );
        self.report_progress(0, None, "write");
        let response = if self.virtual_tables.contains(table) {
            self.virtual_tables
                .delete_matching(table, condition, plan.as_ref(), options)?
        } else {
            self.backend
                .delete_matching(table, condition, plan.as_ref(), options)?
        };
        self.capture_capacity(response.capacity)?;
        self.report_progress(
            response.output as u64,
            Some(response.output as u64),
            "write",
        );
        Ok(StatementResult::Affected(response.output))
    }

    fn update(
        &mut self,
        table: &str,
        update: &UpdateExpr,
        condition: Option<&Condition>,
        options: &QueryOptions,
        returns: Option<&str>,
    ) -> Result<StatementResult, EngineError> {
        let return_items = returns.is_some_and(|value| {
            value
                .split_whitespace()
                .any(|part| part.eq_ignore_ascii_case("NEW"))
        });
        if let Some(keys_in) = &options.keys_in {
            validate_mutation_keys_in(options)?;
            let keys = self.keys_in_items(table, keys_in)?;
            self.record_with_kwargs(
                "update_item",
                table,
                &explain_kwargs_for_mutation(Some(update), condition),
            );
            let response = self.update_key_chunks(table, &keys, update, condition, return_items)?;
            return finalize_update_result(response);
        }
        if condition.is_some() {
            self.record_update_read(table, condition, options);
        } else {
            self.record("scan", table);
        }
        self.record_with_kwargs(
            "update_item",
            table,
            &explain_kwargs_for_mutation(Some(update), condition),
        );
        self.report_progress(0, None, "write");
        let response = if self.virtual_tables.contains(table) {
            self.virtual_tables
                .update_matching(table, update, condition, return_items)?
        } else {
            self.backend
                .update_matching(table, update, condition, return_items)?
        };
        self.capture_capacity(response.capacity.clone())?;
        self.report_progress(
            response.output as u64,
            Some(response.output as u64),
            "write",
        );
        finalize_update_result(response)
    }

    fn scan(
        &mut self,
        table: &str,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        self.ensure_save_path(options)?;
        let result = if options.keys_in.is_some() {
            self.capture_query_context(table, selection, options, None)?;
            self.execute_keys_in_read(table, selection, condition, options)?
        } else {
            let plan =
                self.plan_read_operation(table, ReadKind::Scan, selection, condition, options)?;
            self.capture_query_context(table, selection, options, Some(&plan))?;
            self.execute_read(table, &plan, selection, condition, options)?
        };
        self.maybe_save(options, result)
    }

    fn select(
        &mut self,
        table: &str,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        self.ensure_save_path(options)?;
        // `WHERE hash IN (…)` and `WHERE (hash, range) IN ((…), …)` name keys, so fetch them
        // the way KEYS IN does instead of filtering a scan.
        if options.keys_in.is_none() {
            if let Some(keys) = self.keys_named_by(table, condition, options)? {
                let options = QueryOptions {
                    keys_in: Some(keys),
                    ..options.clone()
                };
                self.capture_query_context(table, selection, &options, None)?;
                let result = self.execute_keys_in_read(table, selection, None, &options)?;
                return self.maybe_save(&options, result);
            }
        }
        let result = if options.keys_in.is_some() {
            self.capture_query_context(table, selection, options, None)?;
            self.execute_keys_in_read(table, selection, condition, options)?
        } else {
            let plan =
                self.plan_read_operation(table, ReadKind::Select, selection, condition, options)?;
            self.capture_query_context(table, selection, options, Some(&plan))?;
            self.execute_read(table, &plan, selection, condition, options)?
        };
        self.maybe_save(options, result)
    }

    fn capture_query_context(
        &mut self,
        table: &str,
        selection: &Selection,
        options: &QueryOptions,
        plan: Option<&QueryPlan>,
    ) -> Result<(), EngineError> {
        let meta = self
            .describe(table, false)?
            .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
        let index = plan.and_then(|plan| plan.index.clone()).or_else(|| {
            options.using_index.as_ref().and_then(|name| {
                if name == "-" {
                    None
                } else {
                    meta.get_index(name).ok()
                }
            })
        });
        let follow_up_batch_get = plan.is_some_and(|plan| plan.follow_up_batch_get);
        self.last_query_context = Some(query_context_from_read(
            meta,
            selection,
            index,
            follow_up_batch_get,
        ));
        Ok(())
    }

    fn ensure_save_path(&self, options: &QueryOptions) -> Result<(), EngineError> {
        let Some(filename) = options.save_file.as_deref() else {
            return Ok(());
        };
        validate_save_path(
            &self
                .file_base
                .resolve(filename)
                .map_err(EngineError::Runtime)?,
            options.save_create_parents,
        )
        .map_err(EngineError::Runtime)
    }

    fn maybe_save(
        &self,
        options: &QueryOptions,
        result: StatementResult,
    ) -> Result<StatementResult, EngineError> {
        let Some(filename) = options.save_file.as_deref() else {
            return Ok(result);
        };
        let StatementResult::Items(items) = result else {
            return Err(EngineError::Runtime(
                "Cannot use count(*) with SAVE".to_string(),
            ));
        };
        let count = save_items(
            &self
                .file_base
                .resolve(filename)
                .map_err(EngineError::Runtime)?,
            &items,
            options.save_create_parents,
        )
        .map_err(|err| EngineError::Runtime(err.to_string()))?;
        Ok(StatementResult::Affected(count))
    }

    fn execute_keys_in_read(
        &mut self,
        table: &str,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        validate_read_keys_in(options, condition)?;
        let keys_in = options.keys_in.as_ref().expect("keys_in checked above");
        let meta = self.lookup_meta(table)?;
        // On a table with a hash and range key, a lone value is a hash key, not a whole key:
        // read every item under it with a query. Whole keys go to one batch get.
        let (whole, hash_only): (Vec<Vec<Value>>, Vec<Vec<Value>>) = if meta.range_key.is_some() {
            keys_in.iter().cloned().partition(|key| key.len() != 1)
        } else {
            (keys_in.clone(), Vec::new())
        };
        let mut results = Vec::new();
        for key in hash_only {
            let hash = key.into_iter().next().expect("one value");
            let condition = Condition::Compare {
                field: meta.hash_key.clone(),
                op: CompareOp::Eq,
                rhs: ConditionOperand::Value(hash),
            };
            let options = QueryOptions {
                keys_in: None,
                ..options.clone()
            };
            let plan = self.plan_read_operation(
                table,
                ReadKind::Select,
                selection,
                Some(&condition),
                &options,
            )?;
            results.push(self.execute_read(table, &plan, selection, Some(&condition), &options)?);
        }
        if !whole.is_empty() {
            results.push(self.batch_get_whole_keys(table, selection, &whole, options)?);
        }
        merge_read_results(results)
    }

    fn batch_get_whole_keys(
        &mut self,
        table: &str,
        selection: &Selection,
        keys_in: &[Vec<Value>],
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        let keys = self.keys_in_items(table, keys_in)?;
        self.record_with_kwargs(
            "batch_get_item",
            table,
            &explain_kwargs_for_projection(selection, options),
        );
        let response = if let Some(scope) = self.query_scope(table) {
            scope.batch_get_keys(table, &keys, options.consistent)?
        } else if self.virtual_tables.contains(table) {
            self.virtual_tables
                .batch_get(table, &keys, options.consistent)?
        } else {
            self.backend
                .batch_get_keys(table, &keys, options.consistent)?
        };
        let capacity = response.capacity.clone();
        self.capture_capacity(capacity)?;
        finalize_read_result(response, selection, options.order_by.as_ref())
    }

    /// The keys a SELECT's WHERE names, when the whole WHERE is `hash IN (…)` or
    /// `(hash, range) IN ((…), …)` on the table. They read like KEYS IN, so LIMIT, USING and
    /// ORDER BY are rejected the same way. Any other WHERE stays a filter.
    fn keys_named_by(
        &self,
        table: &str,
        condition: Option<&Condition>,
        _options: &QueryOptions,
    ) -> Result<Option<Vec<Vec<Value>>>, EngineError> {
        let Some(condition) = condition else {
            return Ok(None);
        };
        let meta = self.lookup_meta(table)?;
        let keys = match condition {
            Condition::In { field, values } if field == &meta.hash_key && !values.is_empty() => {
                values.iter().map(|value| vec![value.clone()]).collect()
            }
            Condition::InTuples { fields, tuples }
                if !tuples.is_empty()
                    && fields.len() == 2
                    && fields[0] == meta.hash_key
                    && meta.range_key.as_ref() == Some(&fields[1]) =>
            {
                tuples.clone()
            }
            _ => return Ok(None),
        };
        Ok(Some(keys))
    }

    fn keys_in_items(&self, table: &str, keys_in: &[Vec<Value>]) -> Result<Vec<Item>, EngineError> {
        let meta = self.lookup_meta(table)?;
        keys_in_to_items(&meta, keys_in)
    }

    fn execute_read(
        &mut self,
        table: &str,
        plan: &QueryPlan,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<StatementResult, EngineError> {
        let ordering = resolve_ordering(plan, options)?;
        let mut kwargs = explain_kwargs_for_plan(plan, condition, selection, options);
        if let Some(forward) = ordering.scan_index_forward {
            kwargs.insert("desc".to_string(), (!forward).to_string());
            kwargs.insert("scan_index_forward".to_string(), forward.to_string());
        }
        let operation = match plan.operation {
            Operation::Query => "query",
            Operation::Scan => "scan",
            Operation::BatchGetKeys => "batch_get_item",
        };
        self.record_with_kwargs(operation, table, &kwargs);
        if plan.follow_up_batch_get {
            self.record("batch_get_item", table);
        }
        let range_key = plan
            .index
            .as_ref()
            .and_then(|index| index.range_key.as_deref());
        let request = ReadRequest {
            operation: operation_to_backend(plan.operation),
            index_name: plan.index.as_ref().and_then(|index| {
                if index.name == "TABLE" {
                    None
                } else {
                    Some(index.name.as_str())
                }
            }),
            key_condition: plan.key_condition.as_ref(),
            filter_condition: plan
                .filter_condition
                .as_ref()
                .or(if plan.key_condition.is_none() {
                    condition
                } else {
                    None
                }),
            condition,
            selection,
            options,
            consistent: options.consistent,
            order_by: options.order_by.as_ref(),
            scan_index_forward: ordering.scan_index_forward,
            range_key,
            follow_up_batch_get: plan.follow_up_batch_get,
        };
        let response = if let Some(scope) = self.query_scope(table) {
            scope.execute_read(table, &request)?
        } else if self.virtual_tables.contains(table) {
            self.virtual_tables.read(table, &request)?
        } else {
            self.backend.execute_read(table, &request)?
        };
        let capacity = response.capacity.clone();
        self.capture_capacity(capacity)?;
        finalize_read_result(response, selection, ordering.client_order_by.as_ref())
    }

    fn alter_table(
        &mut self,
        table: &str,
        action: &dql_parser::AlterAction,
    ) -> Result<StatementResult, EngineError> {
        if self.virtual_tables.contains(table) {
            return Err(EngineError::Runtime(format!(
                "'{table}' is not a DynamoDB table"
            )));
        }
        self.record("update_table", table);
        let response = self.backend.alter_table(table, action)?;
        self.capture_capacity(response.capacity)?;
        Ok(StatementResult::Status(response.output))
    }

    fn load(&mut self, file: &str, table: &str) -> Result<StatementResult, EngineError> {
        self.record("batch_write_item", table);
        let path = self.file_base.resolve(file).map_err(EngineError::Runtime)?;
        let items =
            load_items_from_file(&path).map_err(|err| EngineError::Runtime(err.to_string()))?;
        let response = self.write_items(table, items)?;
        Ok(StatementResult::Affected(response.output))
    }

    pub fn ls_report(
        &mut self,
        pattern: Option<&str>,
        refresh: bool,
        background: bool,
        metrics: bool,
    ) -> Result<LsReport, EngineError> {
        let metrics_note = if metrics { self.metrics_note() } else { None };
        let refresh_hint = self.prepare_ls_cache(refresh, background)?;
        self.record("list_tables", pattern.unwrap_or("*"));
        let hint = refresh_hint.or_else(|| self.cache_hint());
        let pattern = pattern.map(str::trim).filter(|pattern| !pattern.is_empty());
        let (rows, note, detail) = if let Some(pattern) = pattern {
            let (filtered, match_note) = self.resolve_ls_names(pattern)?;
            match filtered.len() {
                0 if is_glob(pattern) => (Vec::new(), merge_ls_note(None, hint), false),
                0 => {
                    return Err(EngineError::Runtime(format!("Table {pattern:?} not found")));
                }
                1 => {
                    let name = filtered[0].clone();
                    let fetch = refresh && !background;
                    self.record("describe_table", &name);
                    if self.virtual_tables.contains(&name) {
                        self.refresh_listed(&name);
                    }
                    let meta = if self.virtual_tables.contains(&name) {
                        Ok(self.virtual_tables.meta(&name))
                    } else if fetch {
                        self.describe_for_ls(&name, true, metrics)
                    } else {
                        match self.cached_definition(&name) {
                            Some(meta) if !metrics => Ok(Some(meta)),
                            _ => self.describe_for_ls(&name, false, metrics),
                        }
                    }?
                    .ok_or_else(|| EngineError::Runtime(format!("Table {name:?} not found")))?;
                    let item_count = self.table_item_count(&name);
                    let (kind, schema) = self.row_kind(&name);
                    (
                        vec![LsRow {
                            meta,
                            item_count,
                            size_bytes: 0,
                            kind,
                            schema,
                        }],
                        merge_ls_note(match_note, hint),
                        true,
                    )
                }
                _ => {
                    let rows = self.ls_rows(&filtered);
                    (rows, merge_ls_note(match_note, hint), false)
                }
            }
        } else {
            let names = self.merged_names(false)?;
            let rows = self.ls_rows(&names);
            (rows, merge_ls_note(None, hint), false)
        };
        Ok(LsReport {
            metrics_note,
            note,
            rows,
            detail,
        })
    }

    fn prepare_ls_cache(
        &mut self,
        refresh: bool,
        background: bool,
    ) -> Result<Option<String>, EngineError> {
        if background {
            if let Some(disk) = &self.disk {
                disk.start_refresh();
            }
            return Ok(None);
        }
        if !refresh {
            return Ok(None);
        }
        let definitions = self.refresh_cached_definitions()?;
        self.cached_table_names(true)?;
        let text = if definitions == 0 {
            "Refreshed the cached table list.".to_string()
        } else if definitions == 1 {
            "Refreshed the cached table list and 1 cached definition.".to_string()
        } else {
            format!("Refreshed the cached table list and {definitions} cached definitions.")
        };
        Ok(Some(text))
    }

    fn cache_hint(&self) -> Option<String> {
        let (refreshing, error) = {
            let disk = self.disk.as_ref()?;
            (disk.refreshing(), disk.last_error())
        };
        if let Some(error) = error {
            if !refreshing {
                return Some(format!("Cache refresh failed: {error}"));
            }
        }
        let age = self
            .names_saved_at_ms()
            .map(age_phrase)
            .unwrap_or_else(|| "just now".to_string());
        if refreshing {
            if self.names_from_cache() {
                return Some(format!(
                    "Showing cached table list from {age}. Refreshing cached tables in the background."
                ));
            }
            return Some("Refreshing cached tables in the background.".to_string());
        }
        if self.names_from_cache() {
            return Some(format!("Showing cached table list from {age}."));
        }
        Some("Fetched the table list.".to_string())
    }

    fn resolve_ls_names(
        &mut self,
        pattern: &str,
    ) -> Result<(Vec<String>, Option<String>), EngineError> {
        let names = self.merged_names(false)?;
        let exact: Vec<String> = names
            .iter()
            .filter(|name| glob_matches(pattern, name))
            .cloned()
            .collect();
        if !exact.is_empty() {
            return Ok((exact, None));
        }
        let tables = self.match_tables(&names);
        match crate::intelligent_matches(&tables, pattern) {
            Ok(hit) => Ok((hit.names, Some(hit.note))),
            Err(_) if is_glob(pattern) => Ok((Vec::new(), None)),
            Err(message) => Err(EngineError::Runtime(message)),
        }
    }

    fn ls_rows(&mut self, names: &[String]) -> Vec<LsRow> {
        let mut rows = Vec::with_capacity(names.len());
        for name in names {
            let hosted = self.virtual_tables.contains(name);
            let meta = if hosted {
                self.refresh_listed(name);
                self.virtual_tables
                    .meta(name)
                    .unwrap_or_else(|| TableMeta::name_only(name))
            } else {
                self.cached_definition(name)
                    .unwrap_or_else(|| TableMeta::name_only(name))
            };
            let item_count = if meta.has_definition() {
                self.table_item_count(name)
            } else {
                0
            };
            let (kind, schema) = self.row_kind(name);
            rows.push(LsRow {
                meta,
                item_count,
                size_bytes: 0,
                kind,
                schema,
            });
        }
        rows
    }

    fn describe_for_ls(
        &mut self,
        name: &str,
        refresh: bool,
        metrics: bool,
    ) -> Result<Option<TableMeta>, EngineError> {
        let mut meta = self.describe(name, refresh)?;
        if metrics {
            if let Some(meta) = meta.as_mut() {
                if !self.virtual_tables.contains(name) {
                    self.backend.attach_consumed_metrics(meta)?;
                }
            }
        }
        Ok(meta)
    }

    fn metrics_note(&self) -> Option<String> {
        if self.backend.is_local() {
            return Some(
                "note: metrics=True has no CloudWatch data for local/memory backends".to_string(),
            );
        }
        #[cfg(not(feature = "cloudwatch"))]
        {
            let _ = self;
            Some("note: CloudWatch metrics require rebuilding with --features watch".to_string())
        }
        #[cfg(feature = "cloudwatch")]
        {
            let _ = self;
            None
        }
    }

    /// Every name in the table list, with saved keys and indexes when a definition exists.
    ///
    /// A table that has never been described stays name-only so it can still match
    /// by name. Definitions are not the list of tables.
    fn match_tables(&mut self, names: &[String]) -> Vec<crate::MatchTable> {
        names
            .iter()
            .map(|name| match self.cached_definition(name) {
                Some(meta) if meta.has_definition() => crate::MatchTable::from_meta(&meta),
                _ => crate::MatchTable::name_only(name),
            })
            .collect()
    }

    fn grant_mcp_read(&mut self, tables: &[String]) -> Result<StatementResult, EngineError> {
        let mut lines = Vec::new();
        for name in tables {
            match self.virtual_tables.kind(name) {
                Some(TableKind::Temp) => lines.push(self.virtual_tables.grant(name)?),
                Some(TableKind::Local) => {
                    return Err(EngineError::Runtime(grant_kind_error(name, "local")));
                }
                Some(TableKind::DynamoDb) | None => {
                    if self.backend.describe_table(name)?.is_some() {
                        return Err(EngineError::Runtime(grant_kind_error(name, "DynamoDB")));
                    }
                    return Err(EngineError::Runtime(format!(
                        "No temp table named '{name}'."
                    )));
                }
            }
        }
        Ok(StatementResult::Status(lines.join("\n")))
    }

    fn revoke_mcp_read(
        &mut self,
        tables: Option<&[String]>,
    ) -> Result<StatementResult, EngineError> {
        let message = match tables {
            None => self.virtual_tables.revoke_all(),
            Some(tables) => tables
                .iter()
                .map(|name| self.virtual_tables.revoke(name))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        Ok(StatementResult::Status(message))
    }

    fn show_mcp_grants(&self) -> Result<StatementResult, EngineError> {
        let grants = self.virtual_tables.granted();
        if grants.is_empty() {
            return Ok(StatementResult::ItemsWithNote {
                items: Vec::new(),
                note: "No MCP grants.".to_string(),
            });
        }
        let items = grants
            .into_iter()
            .map(|grant| {
                let mut item = Item::new();
                item.insert("columns".to_string(), Value::String(grant.columns_text));
                item.insert("granted_at".to_string(), Value::String(grant.granted_at));
                item.insert("query".to_string(), Value::String(grant.query));
                item.insert("rows".to_string(), Value::Number(grant.rows.to_string()));
                item.insert("table".to_string(), Value::String(grant.name));
                item
            })
            .collect();
        Ok(StatementResult::Items(items))
    }

    fn show_tables(&mut self, like: Option<&str>) -> Result<StatementResult, EngineError> {
        self.record("list_tables", like.unwrap_or("*"));
        // Running the statement reloads the list and definitions already saved.
        // Tables that have never been fetched stay name-only. The table browser,
        // search, and lint still read the saved snapshots and do not reload on their own.
        self.refresh_cached_definitions()?;
        let mut names = self.merged_names(true)?;
        let Some(pattern) = like else {
            names.sort();
            // An empty note marks the full list. The CLI turns it into the same
            // summary `ls` prints; the items stay the name rows for JSON.
            return Ok(StatementResult::ItemsWithNote {
                items: name_items(&names),
                note: String::new(),
            });
        };
        let exact: Vec<String> = names
            .iter()
            .filter(|name| sql_like(name, pattern))
            .cloned()
            .collect();
        if !exact.is_empty() {
            let mut exact = exact;
            exact.sort();
            return Ok(StatementResult::Items(name_items(&exact)));
        }
        let tables = self.match_tables(&names);
        match crate::intelligent_like_matches(&tables, pattern) {
            Ok(hit) => Ok(StatementResult::ItemsWithNote {
                items: name_items(&hit.names),
                note: hit.note,
            }),
            Err(_) => Ok(StatementResult::Items(Vec::new())),
        }
    }

    fn describe_statement(&mut self, table: &str) -> Result<StatementResult, EngineError> {
        self.record("describe_table", table);
        let meta = self
            .describe(table, true)?
            .ok_or_else(|| EngineError::Runtime(format!("Table {table:?} not found")))?;
        let text = self.present_description(table, &meta, self.table_item_count(table));
        Ok(StatementResult::Schema(text))
    }

    fn dump_schema(&mut self, tables: Option<&[String]>) -> Result<StatementResult, EngineError> {
        self.record("dump_schema", "*");
        let names = match tables {
            Some(names) => names.to_vec(),
            None => self.table_names()?,
        };
        let mut lines = Vec::new();
        for name in names {
            if let Some(line) = self.virtual_tables.schema_line(&name) {
                lines.push(line.trim_end_matches(';').to_string());
                continue;
            }
            let table = self
                .backend
                .describe_table(&name)?
                .ok_or_else(|| EngineError::Runtime(format!("Table '{name}' not found")))?;
            lines.push(table.schema_dql().trim_end_matches(';').to_string());
        }
        Ok(StatementResult::Schema(lines.join("\n\n")))
    }

    fn explain(&mut self, inner: &Statement) -> Result<StatementResult, EngineError> {
        let previous = self.explain;
        let previous_log = std::mem::take(&mut self.explain_log);
        self.explain = true;
        let result = self.run(inner);
        self.explain = previous;
        let log = std::mem::replace(&mut self.explain_log, previous_log).join("\n");
        if log.is_empty() {
            result.map(|_| StatementResult::Schema(log))
        } else {
            Ok(StatementResult::Schema(log))
        }
    }

    fn record(&mut self, operation: &str, target: &str) {
        self.record_with_kwargs(operation, target, &BTreeMap::new());
    }

    fn record_with_kwargs(
        &mut self,
        operation: &str,
        target: &str,
        kwargs: &BTreeMap<String, String>,
    ) {
        if self.explain {
            if kwargs.is_empty() {
                self.explain_log.push(format!("{operation} {target}"));
            } else {
                self.explain_log.push(format!(
                    "{operation} {target} {}",
                    format_explain_kwargs(kwargs)
                ));
            }
        }
    }

    fn apply_throttle_config(&mut self, throttle: Option<&ThrottleConfig>) {
        self.rate_limit =
            throttle.map(|config| RateLimit::new(config.read_per_second, config.write_per_second));
    }

    fn record_planned_read(
        &mut self,
        table: &str,
        plan: &QueryPlan,
        condition: Option<&Condition>,
        selection: &Selection,
        options: &QueryOptions,
    ) {
        let operation = match plan.operation {
            Operation::Query => "query",
            Operation::Scan => "scan",
            Operation::BatchGetKeys => "batch_get_item",
        };
        self.record_with_kwargs(
            operation,
            table,
            &explain_kwargs_for_plan(plan, condition, selection, options),
        );
    }

    fn record_update_read(
        &mut self,
        table: &str,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) {
        match self.plan_read_operation(table, ReadKind::Scan, &Selection::All, condition, options) {
            Ok(plan) => self.record_planned_read(table, &plan, condition, &Selection::All, options),
            Err(_) => self.record("scan", table),
        }
    }

    fn plan_read_operation(
        &self,
        table: &str,
        kind: ReadKind,
        selection: &Selection,
        condition: Option<&Condition>,
        options: &QueryOptions,
    ) -> Result<QueryPlan, EngineError> {
        let meta = self.lookup_meta(table)?;
        if let Some(condition) = condition {
            let _ =
                render_condition(condition).map_err(|err| EngineError::Runtime(err.to_string()))?;
        }
        let _ = render_projection(selection);
        let allow_select_scan = match kind {
            ReadKind::Select => self.allow_select_scan,
            ReadKind::Scan => true,
        };
        plan_read(PlanInput {
            table: &meta,
            kind,
            condition,
            selection: Some(selection),
            using_index: options.using_index.as_deref(),
            allow_select_scan,
        })
        .map_err(plan_error_to_engine_error)
    }

    fn analyze(&mut self, inner: &Statement) -> Result<StatementResult, EngineError> {
        let previous = self.analyzing;
        self.analyzing = true;
        let result = self.run(inner);
        self.analyzing = previous;
        result
    }

    fn capture_capacity(&mut self, capacity: Option<CapacityRecord>) -> Result<(), EngineError> {
        let Some(capacity) = capacity else {
            return Ok(());
        };
        self.statement_capacity.push(capacity.clone());
        if self.analyzing {
            self.consumed_capacities.push(capacity.clone());
        }
        if let Some(rate_limit) = self.rate_limit.as_mut() {
            let wait = rate_limit.on_capacity(capacity.read_units, capacity.write_units);
            self.cancel.sleep(wait)?;
        }
        Ok(())
    }
}

fn decorate_description(text: String, kind: TableKind, schema: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some(pos) = lines.iter().position(|line| line.starts_with("Name:")) {
        lines.insert(pos + 1, format!("Type: {}", kind.label()));
    }
    if let Some(pos) = lines.iter().position(|line| line.starts_with("CREATE ")) {
        lines.truncate(pos);
        while lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
    }
    if !schema.is_empty() {
        lines.push(String::new());
        lines.push(schema.to_string());
    }
    lines.join("\n")
}

#[derive(Debug, Clone, PartialEq)]
pub struct LsRow {
    pub meta: TableMeta,
    pub item_count: usize,
    pub size_bytes: u64,
    pub kind: TableKind,
    /// `CREATE LOCALTABLE` or `CREATE TEMPTABLE` text. DynamoDB rows leave this empty.
    pub schema: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LsReport {
    pub metrics_note: Option<String>,
    /// Intelligent-match note and the `cache:` line, joined the way `ls` prints them.
    pub note: Option<String>,
    pub rows: Vec<LsRow>,
    pub detail: bool,
}

impl LsReport {
    pub fn message(&self) -> String {
        let body = if self.detail {
            let row = &self.rows[0];
            let text = crate::format_table_description(&row.meta, row.item_count, row.size_bytes);
            match &row.schema {
                Some(schema) => decorate_description(text, row.kind, schema),
                None => text,
            }
        } else {
            let rows: Vec<_> = self
                .rows
                .iter()
                .map(|row| (&row.meta, row.item_count, row.size_bytes))
                .collect();
            crate::format_table_summary(&rows)
        };
        let mut text = String::new();
        if let Some(note) = &self.metrics_note {
            text.push_str(note);
            text.push('\n');
        }
        if let Some(note) = self.note.as_deref().filter(|note| !note.is_empty()) {
            text.push_str(note);
            text.push_str("\n\n");
        }
        text.push_str(body.trim_end());
        text
    }
}

pub fn age_phrase(saved_at_ms: u64) -> String {
    let elapsed = now_ms().saturating_sub(saved_at_ms) / 1000;
    if elapsed < 5 {
        "just now".to_string()
    } else if elapsed < 60 {
        format!("{elapsed}s ago")
    } else if elapsed < 3600 {
        format!("{}m ago", elapsed / 60)
    } else {
        format!("{}h ago", elapsed / 3600)
    }
}

fn is_glob(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?')
}

fn glob_matches(pattern: &str, name: &str) -> bool {
    glob::Pattern::new(pattern)
        .map(|pattern| pattern.matches(name))
        .unwrap_or(false)
}

fn merge_ls_note(note: Option<String>, hint: Option<String>) -> Option<String> {
    match (
        note.filter(|text| !text.is_empty()),
        hint.filter(|text| !text.is_empty()),
    ) {
        (Some(note), Some(hint)) => Some(format!("{note}\ncache: {hint}")),
        (Some(note), None) => Some(note),
        (None, Some(hint)) => Some(format!("cache: {hint}")),
        (None, None) => None,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn format_explain_kwargs(kwargs: &BTreeMap<String, String>) -> String {
    let parts = kwargs
        .iter()
        .map(|(key, value)| format!("'{key}': {value:?}"))
        .collect::<Vec<_>>();
    format!("{{{}}}", parts.join(", "))
}

fn explain_kwargs_for_plan(
    plan: &QueryPlan,
    condition: Option<&Condition>,
    selection: &Selection,
    options: &QueryOptions,
) -> BTreeMap<String, String> {
    let mut kwargs = BTreeMap::new();
    let mut rendered = Vec::new();
    if let Some(index) = &plan.index {
        kwargs.insert("index".to_string(), index.name.clone());
    }
    if let Some(key_condition) = &plan.key_condition {
        if let Ok(expression) = render_condition(key_condition) {
            kwargs.insert("key_condition".to_string(), expression.expression.clone());
            rendered.push(expression);
        }
    }
    // Same filter the read sends: the planner's filter, or the whole predicate
    // when the read is a scan with no key condition.
    let filter = plan
        .filter_condition
        .as_ref()
        .or(if plan.key_condition.is_none() {
            condition
        } else {
            None
        });
    if let Some(filter) = filter {
        if let Ok(expression) = render_condition(filter) {
            let expression = shift_rendered_expression(&expression, &rendered_refs(&rendered));
            kwargs.insert("filter".to_string(), expression.expression.clone());
            rendered.push(expression);
        }
    }
    let projection = render_projection(selection);
    if !projection.expression.is_empty() {
        let projection = shift_rendered_expression(&projection, &rendered_refs(&rendered));
        kwargs.insert("attributes".to_string(), projection.expression.clone());
        rendered.push(projection);
    }
    insert_expression_bindings(&mut kwargs, &rendered);
    if options.consistent {
        kwargs.insert("consistent".to_string(), "true".to_string());
    }
    kwargs
}

fn explain_kwargs_for_projection(
    selection: &Selection,
    options: &QueryOptions,
) -> BTreeMap<String, String> {
    let mut kwargs = BTreeMap::new();
    let projection = render_projection(selection);
    if !projection.expression.is_empty() {
        kwargs.insert("attributes".to_string(), projection.expression.clone());
        insert_expression_bindings(&mut kwargs, &[projection]);
    }
    if options.consistent {
        kwargs.insert("consistent".to_string(), "true".to_string());
    }
    kwargs
}

fn explain_kwargs_for_mutation(
    update: Option<&UpdateExpr>,
    condition: Option<&Condition>,
) -> BTreeMap<String, String> {
    let mut kwargs = BTreeMap::new();
    let mut rendered = Vec::new();
    if let Some(update) = update {
        if let Ok(expression) = render_update(update) {
            if !expression.expression.is_empty() {
                kwargs.insert("expression".to_string(), expression.expression.clone());
                rendered.push(expression);
            }
        }
    }
    if let Some(condition) = condition {
        if let Ok(expression) = render_condition(condition) {
            let expression = shift_rendered_expression(&expression, &rendered_refs(&rendered));
            kwargs.insert("condition".to_string(), expression.expression.clone());
            rendered.push(expression);
        }
    }
    insert_expression_bindings(&mut kwargs, &rendered);
    kwargs
}

fn rendered_refs(parts: &[RenderedExpression]) -> Vec<&RenderedExpression> {
    parts.iter().collect()
}

fn insert_expression_bindings(kwargs: &mut BTreeMap<String, String>, parts: &[RenderedExpression]) {
    let merged = merge_rendered_placeholders(&rendered_refs(parts));
    if let Some(names) = merged.attribute_names {
        kwargs.insert(
            "attribute_names".to_string(),
            format_attribute_names(&names),
        );
    }
    if let Some(values) = merged.expression_values {
        kwargs.insert(
            "expression_values".to_string(),
            format_expression_values(&values),
        );
    }
}

fn format_attribute_names(names: &BTreeMap<String, String>) -> String {
    let body = names
        .iter()
        .map(|(placeholder, name)| format!("{placeholder:?}: {name:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{body}}}")
}

fn format_expression_values(values: &BTreeMap<String, DynamoValue>) -> String {
    let body = values
        .iter()
        .map(|(placeholder, value)| format!("{placeholder:?}: {}", format_dynamo_literal(value)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{{body}}}")
}

fn format_dynamo_literal(value: &DynamoValue) -> String {
    match value {
        DynamoValue::Null(_) => "null".to_string(),
        DynamoValue::Bool(value) => value.to_string(),
        DynamoValue::Number(value) => value.clone(),
        DynamoValue::String(value) | DynamoValue::Binary(value) => format!("{value:?}"),
        DynamoValue::NumberSet(values) => format!("[{}]", values.join(", ")),
        DynamoValue::StringSet(values) | DynamoValue::BinarySet(values) => {
            let inner = values
                .iter()
                .map(|value| format!("{value:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{inner}]")
        }
        DynamoValue::List(values) => {
            let inner = values
                .iter()
                .map(format_dynamo_literal)
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{inner}]")
        }
        DynamoValue::Map(values) => {
            let inner = values
                .iter()
                .map(|(key, value)| format!("{key:?}: {}", format_dynamo_literal(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{inner}}}")
        }
    }
}

fn plan_error_to_engine_error(err: PlanError) -> EngineError {
    match err {
        PlanError::SelectScanRejected => EngineError::Runtime(
            "Cannot perform SELECT without an indexed WHERE clause. Use SCAN or specify USING -"
                .to_string(),
        ),
        PlanError::AmbiguousIndex(names) => {
            EngineError::Runtime(format!("Ambiguous index selection: {}", names.join(", ")))
        }
        PlanError::CannotScanLocalIndex(name) => {
            EngineError::Runtime(format!("Cannot scan local index '{name}'"))
        }
        PlanError::UnknownIndex(name) => EngineError::Runtime(format!("Unknown index '{name}'")),
    }
}

fn operation_to_backend(operation: Operation) -> ReadOperation {
    match operation {
        Operation::Query => ReadOperation::Query,
        Operation::Scan => ReadOperation::Scan,
        Operation::BatchGetKeys => ReadOperation::BatchGetKeys,
    }
}

fn validate_read_keys_in(
    options: &QueryOptions,
    condition: Option<&Condition>,
) -> Result<(), EngineError> {
    if options.limit.is_some() {
        return Err(EngineError::Runtime(
            "Cannot use LIMIT with KEYS IN".to_string(),
        ));
    }
    if options.using_index.is_some() {
        return Err(EngineError::Runtime(
            "Cannot use USING with KEYS IN".to_string(),
        ));
    }
    if options.order_by.is_some() {
        return Err(EngineError::Runtime(
            "Cannot use ORDER BY with KEYS IN".to_string(),
        ));
    }
    if condition.is_some() {
        return Err(EngineError::Runtime(
            "Cannot use WHERE with KEYS IN".to_string(),
        ));
    }
    Ok(())
}

fn validate_mutation_keys_in(options: &QueryOptions) -> Result<(), EngineError> {
    if options.using_index.is_some() {
        return Err(EngineError::Runtime(
            "Cannot use USING with KEYS IN".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OrderingPolicy {
    /// `Some(true)` → ScanIndexForward true (ASC); `Some(false)` → DESC.
    scan_index_forward: Option<bool>,
    client_order_by: Option<OrderBy>,
}

/// Mirror Python `order()` / `_select` ASC/DESC and ORDER BY handling.
fn resolve_ordering(
    plan: &QueryPlan,
    options: &QueryOptions,
) -> Result<OrderingPolicy, EngineError> {
    // Bare ASC/DESC (or ORDER BY … ASC|DESC) sets `options.descending`.
    if options.descending.is_some()
        && options.order_by.is_none()
        && plan.operation == Operation::Scan
    {
        return Err(EngineError::Runtime(
            "No index found for query, cannot use ASC or DESC without ORDER BY <field>".to_string(),
        ));
    }

    let reverse = options.descending == Some(true);
    let range_key = plan
        .index
        .as_ref()
        .and_then(|index| index.range_key.as_deref());
    let order_field = options.order_by.as_ref().map(|order| order.field.as_str());

    let scan_index_forward = if plan.operation == Operation::Query && options.descending.is_some() {
        if order_field.is_none() || order_field == range_key {
            Some(!reverse)
        } else {
            None
        }
    } else {
        None
    };

    let client_order_by = match &options.order_by {
        Some(order_by) if plan.index.is_none() || range_key != Some(order_by.field.as_str()) => {
            Some(OrderBy {
                field: order_by.field.clone(),
                descending: reverse || order_by.descending,
            })
        }
        _ => None,
    };

    Ok(OrderingPolicy {
        scan_index_forward,
        client_order_by,
    })
}

fn finalize_update_result(
    response: BackendResponse<usize>,
) -> Result<StatementResult, EngineError> {
    if let Some(items) = response.updated_items {
        Ok(StatementResult::Items(items))
    } else {
        Ok(StatementResult::Affected(response.output))
    }
}

/// One result from several reads of the same table: rows in order, counts added.
fn merge_read_results(results: Vec<StatementResult>) -> Result<StatementResult, EngineError> {
    let mut items = Vec::new();
    let mut count = 0;
    let mut counted = false;
    for result in results {
        match result {
            StatementResult::Items(rows) => items.extend(rows),
            StatementResult::Affected(n) => {
                counted = true;
                count += n;
            }
            other => return Ok(other),
        }
    }
    Ok(if counted {
        StatementResult::Affected(count)
    } else {
        StatementResult::Items(items)
    })
}

/// DynamoDB table names are 3 to 255 characters from `[A-Za-z0-9_.-]`.
fn dynamodb_name_allowed(name: &str) -> bool {
    let len = name.chars().count();
    (3..=255).contains(&len)
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

/// DescribeTable rejects a name it could never store. Local says "Invalid
/// table/index name". AWS says the `tableName` member failed a constraint.
/// Either one means the table is absent, not that the call failed.
fn dynamodb_rejects_table_name(err: &EngineError) -> bool {
    let EngineError::Runtime(message) = err else {
        return false;
    };
    if message.contains("Invalid table/index name") {
        return true;
    }
    message.contains("ValidationException") && message.contains("tableName")
}

fn scope_has(scope: &MemoryBackend, name: &str) -> bool {
    scope.describe_table(name).ok().flatten().is_some()
}

fn statement_items(result: StatementResult) -> Result<Vec<Item>, EngineError> {
    match result {
        StatementResult::Items(items) => Ok(items),
        StatementResult::ItemsWithNote { items, .. } => Ok(items),
        _ => Err(EngineError::Runtime(
            "JOIN expected rows from each side".to_string(),
        )),
    }
}

fn join_value_key(value: &Value) -> String {
    format!("{value:?}")
}

fn row_join_value<'a>(row: &'a Item, table: Option<&str>, attr: &str) -> Option<&'a Value> {
    if let Some(table) = table {
        if let Some(value) = row.get(&format!("{table}.{attr}")) {
            return Some(value);
        }
    }
    row.get(attr)
}

fn merge_equijoin(
    left_rows: Vec<Item>,
    right_rows: Vec<Item>,
    left_table: Option<&str>,
    left_attr: &str,
    right_attr: &str,
    right_table: &str,
) -> Vec<Item> {
    let mut buckets: HashMap<String, Vec<Item>> = HashMap::new();
    for row in right_rows {
        let Some(value) = row.get(right_attr) else {
            continue;
        };
        buckets.entry(join_value_key(value)).or_default().push(row);
    }
    let mut merged = Vec::new();
    for left in left_rows {
        let Some(value) = row_join_value(&left, left_table, left_attr) else {
            continue;
        };
        let Some(matches) = buckets.get(&join_value_key(value)) else {
            continue;
        };
        for right in matches {
            merged.push(merge_join_row(left.clone(), right, right_table));
        }
    }
    merged
}

fn merge_join_row(mut left: Item, right: &Item, right_table: &str) -> Item {
    for (key, value) in right {
        if !left.contains_key(key) {
            left.insert(key.clone(), value.clone());
            continue;
        }
        if left.get(key) == Some(value) {
            continue;
        }
        left.insert(format!("{right_table}.{key}"), value.clone());
    }
    left
}

fn finalize_read_result(
    mut response: BackendResponse<Vec<Item>>,
    selection: &Selection,
    order_by: Option<&OrderBy>,
) -> Result<StatementResult, EngineError> {
    if matches!(selection, Selection::CountAll) {
        let count = response.count.unwrap_or(response.output.len());
        return Ok(StatementResult::Affected(count));
    }
    if let Some(order_by) = order_by {
        sort_items(&mut response.output, order_by);
    }
    apply_projection(&mut response.output, selection);
    Ok(StatementResult::Items(response.output))
}

fn normalize_insert_value(value: Value) -> Value {
    match value {
        Value::Timestamp(expr) => Value::Number(resolve_timestamp(&expr).to_string()),
        other => other,
    }
}

fn apply_projection(items: &mut [Item], selection: &Selection) {
    let Selection::Items(projections) = selection else {
        return;
    };
    let simple = projections.iter().all(|item| {
        item.expression
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
    });
    if simple {
        for item in items.iter_mut() {
            let mut projected = Item::new();
            for entry in projections {
                if let Some(value) = item.get(entry.expression.trim()) {
                    let key = entry
                        .alias
                        .clone()
                        .unwrap_or_else(|| entry.expression.trim().to_string());
                    projected.insert(key, value.clone());
                }
            }
            *item = projected;
        }
        return;
    }
    for item in items.iter_mut() {
        *item = project_selection(item, selection);
    }
}

fn sort_items(items: &mut [Item], order_by: &OrderBy) {
    items.sort_by(|left, right| {
        let left_value = left.get(&order_by.field);
        let right_value = right.get(&order_by.field);
        let ordering = compare_sort_values(left_value, right_value);
        if order_by.descending {
            ordering.reverse()
        } else {
            ordering
        }
    });
}

fn name_items(names: &[String]) -> Vec<Item> {
    names
        .iter()
        .map(|name| {
            let mut item = Item::new();
            item.insert("name".to_string(), Value::String(name.clone()));
            item
        })
        .collect()
}

/// SQL `LIKE`: `%` is any sequence, `_` is one character. Matching is case-sensitive.
fn sql_like(text: &str, pattern: &str) -> bool {
    fn matches(text: &[char], pattern: &[char]) -> bool {
        let mut text_index = 0;
        let mut pattern_index = 0;
        let mut wildcard_pattern: Option<usize> = None;
        let mut wildcard_text = 0;
        while text_index < text.len() {
            if pattern_index < pattern.len()
                && (pattern[pattern_index] == '_' || pattern[pattern_index] == text[text_index])
            {
                text_index += 1;
                pattern_index += 1;
                continue;
            }
            if pattern_index < pattern.len() && pattern[pattern_index] == '%' {
                wildcard_pattern = Some(pattern_index);
                wildcard_text = text_index;
                pattern_index += 1;
                continue;
            }
            if let Some(saved) = wildcard_pattern {
                wildcard_text += 1;
                text_index = wildcard_text;
                pattern_index = saved + 1;
                continue;
            }
            return false;
        }
        while pattern_index < pattern.len() && pattern[pattern_index] == '%' {
            pattern_index += 1;
        }
        pattern_index == pattern.len()
    }

    matches(
        &text.chars().collect::<Vec<_>>(),
        &pattern.chars().collect::<Vec<_>>(),
    )
}

fn grant_kind_error(name: &str, kind: &str) -> String {
    format!(
        "'{name}' is a {kind} table. Only temp tables can be granted: CREATE TEMPTABLE name AS (SELECT …), then GRANT MCP READ ON TEMPTABLE name."
    )
}

fn compare_sort_values(left: Option<&Value>, right: Option<&Value>) -> std::cmp::Ordering {
    match (left, right) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(left), Some(right)) => match (left, right) {
            (Value::Number(left), Value::Number(right)) => left
                .parse::<f64>()
                .unwrap_or(0.0)
                .partial_cmp(&right.parse::<f64>().unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal),
            (Value::String(left), Value::String(right)) => left.cmp(right),
            _ => std::cmp::Ordering::Equal,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemoryBackend;

    #[test]
    fn a_name_dynamodb_cannot_store_is_not_an_existing_table() {
        let local = EngineError::Runtime(
            "ValidationException: Invalid table/index name.  Table/index names must be between 3 and 255 characters long, and may contain only the characters a-z, A-Z, 0-9, '_', '-', and '.'".to_string(),
        );
        let aws_length = EngineError::Runtime(
            "ValidationException: 1 validation error detected: Value 'o' at 'tableName' failed to satisfy constraint: Member must have length greater than or equal to 3".to_string(),
        );
        let aws_pattern = EngineError::Runtime(
            "ValidationException: 1 validation error detected: Value 'a b' at 'tableName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+".to_string(),
        );
        assert!(dynamodb_rejects_table_name(&local));
        assert!(dynamodb_rejects_table_name(&aws_length));
        assert!(dynamodb_rejects_table_name(&aws_pattern));
        assert!(!dynamodb_name_allowed("o"));
        assert!(!dynamodb_name_allowed("ab"));
        assert!(dynamodb_name_allowed("abc"));
        assert!(dynamodb_name_allowed("a.b_c-1"));
        assert!(!dynamodb_name_allowed("a b"));
        assert!(!dynamodb_name_allowed(&"a".repeat(256)));
        assert!(!dynamodb_rejects_table_name(&EngineError::Runtime(
            "ResourceNotFoundException: Requested resource not found".to_string(),
        )));
        assert!(!dynamodb_rejects_table_name(&EngineError::Runtime(
            "ValidationException: The request was missing a required parameter".to_string(),
        )));
        assert!(!dynamodb_rejects_table_name(&EngineError::Cancelled));
    }

    #[test]
    fn with_keeps_rows_for_one_query_and_does_not_register_a_temp_table() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE posts (id STRING HASH KEY, customer STRING)")
            .unwrap();
        engine
            .execute("INSERT INTO posts (id, customer) VALUES ('a', 'c1'), ('b', 'c2')")
            .unwrap();
        engine
            .execute("CREATE TEMPTABLE kept AS (SCAN * FROM posts)")
            .unwrap();
        engine.explain = true;
        engine.explain_log.clear();

        let filtered = engine
            .execute(
                "WITH orders AS (SCAN * FROM posts) SELECT customer FROM orders WHERE id = 'b'",
            )
            .unwrap();
        match filtered {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].get("customer"),
                    Some(&Value::String("c2".to_string()))
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let log = engine.explain_log.join("\n");
        assert!(
            !log.contains("create_table"),
            "WITH must not record a table create: {log}"
        );
        assert!(!engine.virtual_tables.contains("orders"));
        assert!(engine.query_scopes.is_empty());
        assert!(engine.virtual_tables.contains("kept"));
        assert!(engine.execute("SCAN * FROM orders").is_err());

        let blocked = engine
            .execute("WITH kept AS (SCAN * FROM posts) SELECT * FROM kept")
            .unwrap_err()
            .to_string();
        assert!(blocked.contains("already exists"), "{blocked}");
        assert_eq!(
            engine.table_item_count("kept"),
            2,
            "a WITH name must not replace a temp table"
        );

        assert!(engine
            .execute("WITH gone AS (SCAN * FROM missing) SELECT * FROM gone")
            .is_err());
        assert!(engine.query_scopes.is_empty());
        assert!(!engine.virtual_tables.contains("gone"));
    }

    #[test]
    fn a_short_with_name_stays_in_memory() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE posts (id STRING HASH KEY, customer STRING)")
            .unwrap();
        engine
            .execute("INSERT INTO posts (id, customer) VALUES ('a', 'c1')")
            .unwrap();
        let joined = engine
            .execute("WITH o AS (SCAN * FROM posts) SCAN customer FROM o")
            .unwrap();
        match joined {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].get("customer"),
                    Some(&Value::String("c1".to_string()))
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(!engine.virtual_tables.contains("o"));

        engine
            .execute("CREATE TEMPTABLE kept AS (WITH o AS (SCAN * FROM posts) SCAN * FROM o)")
            .unwrap();
        let kept = engine.execute("SCAN * FROM kept").unwrap();
        match kept {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].get("id"), Some(&Value::String("a".to_string())));
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(engine.execute("SCAN * FROM o").is_err());
    }

    #[test]
    fn two_queries_can_reuse_the_same_with_names() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE posts (id STRING HASH KEY, customer STRING)")
            .unwrap();
        engine
            .execute("CREATE TABLE customers (id STRING HASH KEY, name STRING)")
            .unwrap();
        engine
            .execute("INSERT INTO posts (id, customer) VALUES ('a', 'c1'), ('b', 'c2')")
            .unwrap();
        engine
            .execute("INSERT INTO customers (id, name) VALUES ('c1', 'Ada'), ('c2', 'Grace')")
            .unwrap();
        engine.explain = true;
        engine.explain_log.clear();

        let first = engine
            .execute(
                "WITH orders AS (SCAN * FROM posts WHERE id = 'a'), \
                      people AS (SCAN * FROM customers WHERE id = 'c1') \
                 SELECT name FROM orders \
                 JOIN people ON orders.customer = people.id",
            )
            .unwrap();
        assert_eq!(names_of(first), vec!["Ada".to_string()]);
        assert!(engine.query_scopes.is_empty());
        assert!(!engine.virtual_tables.contains("orders"));
        assert!(!engine.virtual_tables.contains("people"));

        let second = engine
            .execute(
                "WITH orders AS (SCAN * FROM posts WHERE id = 'b'), \
                      people AS (SCAN * FROM customers WHERE id = 'c2') \
                 SELECT name FROM orders \
                 JOIN people ON orders.customer = people.id",
            )
            .unwrap();
        assert_eq!(names_of(second), vec!["Grace".to_string()]);
        assert!(engine.query_scopes.is_empty());
        assert!(!engine.virtual_tables.contains("orders"));
        assert!(!engine.virtual_tables.contains("people"));

        let script = engine
            .execute(
                "WITH orders AS (SCAN * FROM posts WHERE id = 'a'), \
                      people AS (SCAN * FROM customers WHERE id = 'c1') \
                 SELECT name FROM orders JOIN people ON orders.customer = people.id; \
                 WITH orders AS (SCAN * FROM posts WHERE id = 'b'), \
                      people AS (SCAN * FROM customers WHERE id = 'c2') \
                 SELECT name FROM orders JOIN people ON orders.customer = people.id",
            )
            .unwrap();
        assert_eq!(
            names_of(script),
            vec!["Grace".to_string()],
            "the second query keeps its own rows when the names match the first"
        );

        let log = engine.explain_log.join("\n");
        assert!(
            !log.contains("create_table"),
            "reused WITH names must not register a temp table: {log}"
        );
        assert!(engine.query_scopes.is_empty());
        assert!(!engine.virtual_tables.contains("orders"));
        assert!(!engine.virtual_tables.contains("people"));
        assert!(engine.execute("SCAN * FROM orders").is_err());
        assert!(engine.execute("SCAN * FROM people").is_err());
    }

    fn names_of(result: StatementResult) -> Vec<String> {
        match result {
            StatementResult::Items(items) => items
                .iter()
                .map(|item| match item.get("name") {
                    Some(Value::String(name)) => name.clone(),
                    other => panic!("expected name, got {other:?}"),
                })
                .collect(),
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn executes_create_insert_scan_script() {
        let mut engine = Engine::new(MemoryBackend::new());
        let result = engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY);
                 INSERT INTO t (id, score) VALUES ('a', 1), ('b', 2);
                 SCAN * FROM t",
            )
            .unwrap();
        match result {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].get("id"), Some(&Value::String("a".to_string())));
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn select_filters_conditions() {
        let mut engine = Engine::new(MemoryBackend::new());
        let result = engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY, score NUMBER);
                 INSERT INTO t (id, score) VALUES ('a', 1), ('b', 2);
                 SELECT * FROM t WHERE id = 'b' AND score >= 2",
            )
            .unwrap();
        match result {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(items[0].get("id"), Some(&Value::String("b".to_string())));
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn scan_populates_last_query_context() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY, score NUMBER);
                 INSERT INTO t (id, score) VALUES ('a', 1);
                 SCAN id, score FROM t",
            )
            .unwrap();
        let context = engine
            .last_query_context()
            .expect("scan should populate query context");
        assert_eq!(context.table.name, "t");
        assert_eq!(context.important_columns(), vec!["id"]);
        assert!(context.preserve_column_order());
    }

    #[test]
    fn describe_reloads_one_table_and_leaves_other_snapshots() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE kept (id STRING HASH KEY);
                 CREATE TABLE other (id STRING HASH KEY)",
            )
            .unwrap();
        engine
            .execute("ALTER TABLE kept SET THROUGHPUT (2, 3)")
            .unwrap();
        engine
            .execute("ALTER TABLE other SET THROUGHPUT (4, 5)")
            .unwrap();
        assert!(engine
            .cached_definition("kept")
            .unwrap()
            .throughput
            .is_none());
        let cached = engine.describe("kept", false).unwrap().unwrap();
        assert!(
            cached.throughput.is_none(),
            "a cached describe stays on the snapshot"
        );

        match engine.execute("DESCRIBE kept").unwrap() {
            StatementResult::Schema(text) => {
                assert!(text.contains("THROUGHPUT (2, 3)"), "{text}");
                assert!(text.contains("Read: 2"), "{text}");
                assert!(text.contains("Write: 3"), "{text}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(engine
            .cached_definition("kept")
            .unwrap()
            .throughput
            .is_some());
        assert!(
            engine
                .cached_definition("other")
                .unwrap()
                .throughput
                .is_none(),
            "DESCRIBE reloads only the named table"
        );
    }

    #[test]
    fn show_tables_like_filters_names() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE alpha_show (id STRING HASH KEY);
                 CREATE TABLE alpha_other (id STRING HASH KEY);
                 CREATE TABLE beta_show (id STRING HASH KEY)",
            )
            .unwrap();
        match engine.execute("SHOW TABLES LIKE 'alpha%'").unwrap() {
            StatementResult::Items(items) => {
                let names: Vec<_> = items
                    .iter()
                    .map(|item| match item.get("name") {
                        Some(Value::String(name)) => name.as_str(),
                        other => panic!("unexpected name: {other:?}"),
                    })
                    .collect();
                assert_eq!(names, vec!["alpha_other", "alpha_show"]);
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'alpha_show'").unwrap() {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].get("name"),
                    Some(&Value::String("alpha_show".to_string()))
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(items.len(), 3);
                assert!(note.is_empty(), "{note}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn show_tables_like_falls_back_to_similar_names_and_related_keys() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE posts_v2 (id STRING HASH KEY);
                 CREATE TABLE nb_posts (id STRING HASH KEY);
                 CREATE TABLE zzposts (id STRING HASH KEY);
                 CREATE TABLE orders (customer_id STRING HASH KEY);
                 CREATE TABLE invoices (customer_id STRING HASH KEY);
                 CREATE TABLE gamma (id STRING HASH KEY)",
            )
            .unwrap();

        match engine.execute("SHOW TABLES LIKE 'posts_v2'").unwrap() {
            StatementResult::Items(items) => {
                assert_eq!(item_names(&items), vec!["posts_v2".to_string()]);
            }
            other => panic!("exact name should stay a plain list: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'post%'").unwrap() {
            StatementResult::Items(items) => {
                assert_eq!(item_names(&items), vec!["posts_v2".to_string()]);
            }
            other => panic!("a LIKE hit should stay a plain list: {other:?}"),
        }
        match engine.execute("SHOW TABLES").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(items.len(), 6);
                assert!(note.is_empty(), "{note}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'post'").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(
                    item_names(&items),
                    vec![
                        "posts_v2".to_string(),
                        "nb_posts".to_string(),
                        "zzposts".to_string()
                    ]
                );
                assert_eq!(
                    note,
                    "No exact match for \"post\", so showing similar names."
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let mut percent = Engine::new(MemoryBackend::new());
        percent
            .execute(
                "CREATE TABLE zzposts (id STRING HASH KEY);
                 CREATE TABLE gamma (id STRING HASH KEY)",
            )
            .unwrap();
        match percent.execute("SHOW TABLES LIKE 'post%'").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(item_names(&items), vec!["zzposts".to_string()]);
                assert_eq!(
                    note,
                    "No exact match for \"post%\", so showing similar names."
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'customer_id'").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(
                    item_names(&items),
                    vec!["orders".to_string(), "invoices".to_string()]
                );
                assert_eq!(
                    note,
                    "No exact match for \"customer_id\", so showing related keys."
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'qqqxxyyzz'").unwrap() {
            StatementResult::Items(items) => assert!(items.is_empty()),
            other => panic!("an unmatched pattern stays empty: {other:?}"),
        }
    }

    #[test]
    fn pattern_matches_names_that_have_no_cached_definition() {
        let mut engine = Engine::new(MemoryBackend::new());
        let mut statements = Vec::new();
        for suffix in 'a'..='j' {
            statements.push(format!("CREATE TABLE shelf_{suffix} (id STRING HASH KEY)"));
        }
        statements.push("CREATE TABLE bookshelf (id STRING HASH KEY)".to_string());
        statements.push("CREATE TABLE pre_shelf_post (id STRING HASH KEY)".to_string());
        statements.push("CREATE TABLE orders (shelf_id STRING HASH KEY)".to_string());
        statements.push("CREATE TABLE gamma (id STRING HASH KEY)".to_string());
        engine.execute(&statements.join("; ")).unwrap();

        let orders = engine.cached_definition("orders").unwrap();
        engine.cached_descriptions.clear();
        engine
            .cached_descriptions
            .insert(orders.name.clone(), orders);
        assert!(engine.cached_definition("shelf_a").is_none());
        assert!(engine.cached_definition("bookshelf").is_none());
        assert!(engine.cached_definition("pre_shelf_post").is_none());
        assert!(engine.cached_definition("orders").unwrap().has_definition());

        let mut expected: Vec<String> = ('a'..='j')
            .map(|suffix| format!("shelf_{suffix}"))
            .collect();
        expected.push("pre_shelf_post".to_string());
        expected.push("bookshelf".to_string());
        expected.push("orders".to_string());

        match engine.execute("SHOW TABLES LIKE 'shelf'").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert_eq!(item_names(&items), expected);
                assert_eq!(
                    note,
                    "No exact match for \"shelf\", so showing similar names and related keys."
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("LS shelf").unwrap() {
            StatementResult::Schema(text) => {
                for name in &expected {
                    assert!(text.contains(name), "{name} missing from {text}");
                }
                assert!(!text.contains("gamma"), "{text}");
                assert!(text.contains("similar names and related keys"), "{text}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        match engine.execute("SHOW TABLES LIKE 'shelf%'").unwrap() {
            StatementResult::Items(items) => {
                let prefix: Vec<String> = ('a'..='j')
                    .map(|suffix| format!("shelf_{suffix}"))
                    .collect();
                assert_eq!(item_names(&items), prefix);
            }
            other => panic!("exact LIKE should use the table list: {other:?}"),
        }
        assert!(
            engine.cached_definition("bookshelf").is_none(),
            "matching must not describe tables that were never cached"
        );
    }

    fn item_names(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item.get("name") {
                Some(Value::String(name)) => name.clone(),
                other => panic!("unexpected name: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn describe_prints_one_table() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE alpha_desc (id STRING HASH KEY, n NUMBER RANGE KEY);
                 CREATE TABLE beta_desc (id STRING HASH KEY)",
            )
            .unwrap();
        match engine.execute("DESCRIBE alpha_desc").unwrap() {
            StatementResult::Schema(text) => {
                assert!(text.contains("Name: alpha_desc"), "{text}");
                assert!(text.contains("Hash Key: id (STRING)"), "{text}");
                assert!(text.contains("Range Key: n (NUMBER)"), "{text}");
                assert!(
                    text.contains(
                        "CREATE TABLE alpha_desc (\n  id STRING HASH KEY,\n  n NUMBER RANGE KEY\n);"
                    ),
                    "{text}"
                );
                assert!(!text.contains("beta_desc"), "{text}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let missing = engine.execute("DESCRIBE missing").unwrap_err();
        assert!(
            missing.to_string().contains("not found"),
            "unexpected error: {missing}"
        );
    }

    #[test]
    fn sql_like_matches_percent_and_underscore() {
        assert!(sql_like("abc", "abc"));
        assert!(sql_like("abc", "a%"));
        assert!(sql_like("abc", "%c"));
        assert!(sql_like("abc", "%b%"));
        assert!(sql_like("abc", "a_c"));
        assert!(sql_like("axxb", "a%b"));
        assert!(sql_like("", "%"));
        assert!(sql_like("", ""));
        assert!(!sql_like("abc", "a_"));
        assert!(!sql_like("abc", "x"));
        assert!(!sql_like("a", ""));
        assert!(!sql_like("Foo", "foo"));
    }

    #[test]
    fn dump_schema_returns_create_statement() {
        let mut engine = Engine::new(MemoryBackend::new());
        let result = engine
            .execute("CREATE TABLE t (id STRING HASH KEY, ts NUMBER RANGE KEY); DUMP SCHEMA")
            .unwrap();
        assert_eq!(
            result,
            StatementResult::Schema(
                "CREATE TABLE t (id STRING HASH KEY, ts NUMBER RANGE KEY)".to_string()
            )
        );
    }

    #[test]
    fn explain_records_backend_operations() {
        let mut engine = Engine::new(MemoryBackend::new());
        let result = engine
            .execute("EXPLAIN CREATE TABLE t (id STRING HASH KEY)")
            .unwrap();
        assert_eq!(
            result,
            StatementResult::Schema("create_table t".to_string())
        );
    }

    #[test]
    fn json_lines_pretty_print_items() {
        let mut item = Item::new();
        item.insert("bin".to_string(), Value::Binary(b"a".to_vec()));
        item.insert("id".to_string(), Value::String("x".to_string()));
        let result = StatementResult::Items(vec![item]);
        assert_eq!(
            result.to_json_lines(),
            "{\n    \"bin\": \"YQ==\",\n    \"id\": \"x\"\n}\n"
        );
    }

    #[test]
    fn analyze_records_backend_capacity() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY);
                 ANALYZE INSERT INTO t (id) VALUES ('a')",
            )
            .unwrap();
        assert_eq!(engine.consumed_capacities().len(), 1);
        assert_eq!(
            engine.consumed_capacities()[0].operation,
            "batch_write_item"
        );
        assert!(engine.consumed_capacities()[0].write_units >= 0.0);
        assert_eq!(engine.statement_capacity().len(), 1);
        assert_eq!(engine.statement_capacity()[0].operation, "batch_write_item");
    }

    #[test]
    fn statement_capacity_follows_the_latest_statement() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY)")
            .unwrap();
        assert!(!engine.statement_capacity().is_empty());
        engine.execute("INSERT INTO t (id) VALUES ('a')").unwrap();
        let write_units: f64 = engine
            .statement_capacity()
            .iter()
            .map(|record| record.write_units)
            .sum();
        assert!(write_units >= 1.0);
        engine.execute("SELECT * FROM t WHERE id = 'a'").unwrap();
        assert!(engine
            .statement_capacity()
            .iter()
            .any(|record| record.operation == "query"));
        assert_eq!(engine.consumed_capacities().len(), 0);
    }

    #[test]
    fn throttle_clause_limits_capacity_consumption() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY)")
            .unwrap();
        let start = std::time::Instant::now();
        engine
            .execute("INSERT INTO t (id) VALUES ('a'), ('b') THROTTLE 1 1")
            .unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(900));
    }

    #[test]
    fn explain_includes_query_kwargs() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY, ts NUMBER INDEX('ts-index'))")
            .unwrap();
        let result = engine
            .execute("EXPLAIN SELECT * FROM t WHERE id = 'a' AND ts < 150")
            .unwrap();
        match result {
            StatementResult::Schema(schema) => {
                assert!(schema.contains("query t"), "{schema}");
                assert!(schema.contains("index"), "{schema}");
                assert!(schema.contains("key_condition"), "{schema}");
                assert!(schema.contains("expression_values"), "{schema}");
                assert!(schema.contains(r#"\"a\""#), "{schema}");
                assert!(schema.contains("150"), "{schema}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn explain_prints_attribute_names_and_values() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY, n NUMBER RANGE KEY)")
            .unwrap();
        let result = engine
            .execute(
                "EXPLAIN SELECT name FROM t WHERE id = 'a' AND n > 1 AND status = 'open' AND name = 'ada'",
            )
            .unwrap();
        match result {
            StatementResult::Schema(schema) => {
                assert!(schema.contains("query t"), "{schema}");
                assert!(schema.contains("id = :v1"), "{schema}");
                assert!(schema.contains("n > :v2"), "{schema}");
                assert!(schema.contains("'attribute_names'"), "{schema}");
                assert!(schema.contains(r#"\"status\""#), "{schema}");
                assert!(schema.contains(r#"\"name\""#), "{schema}");
                assert!(schema.contains("'expression_values'"), "{schema}");
                assert!(schema.contains(r#"\"a\""#), "{schema}");
                assert!(schema.contains(r#"\"open\""#), "{schema}");
                assert!(schema.contains(r#"\"ada\""#), "{schema}");
                assert!(schema.contains(":v2"), "{schema}");
                assert!(!schema.contains(":v5"), "{schema}");
                assert!(schema.contains("'filter'"), "{schema}");
                assert!(schema.contains("'attributes'"), "{schema}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn explain_key_query_does_not_repeat_the_key_as_a_filter() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY, n NUMBER RANGE KEY)")
            .unwrap();
        let result = engine
            .execute("EXPLAIN SELECT * FROM t WHERE id = 'a' AND n > 1")
            .unwrap();
        match result {
            StatementResult::Schema(schema) => {
                assert!(schema.contains("id = :v1"), "{schema}");
                assert!(schema.contains("n > :v2"), "{schema}");
                assert!(schema.contains(r#"\"a\""#), "{schema}");
                assert!(!schema.contains("'filter'"), "{schema}");
                assert!(!schema.contains(":v3"), "{schema}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn load_csv_writes_items() {
        let dir = std::env::temp_dir().join("dql_engine_load_csv");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("items.csv");
        std::fs::write(&path, "id,foo\na,1\nb,2\n").unwrap();

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE destination (id STRING HASH KEY)")
            .unwrap();
        engine
            .execute(&format!("LOAD '{}' INTO destination", path.display()))
            .unwrap();
        let result = engine.execute("SCAN * FROM destination").unwrap();
        match result {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 2);
                let a = items
                    .iter()
                    .find(|item| item.get("id") == Some(&Value::String("a".to_string())))
                    .unwrap();
                assert_eq!(a.get("foo"), Some(&Value::Number("1".to_string())));
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn save_and_load_json_csv_gzip_round_trip() {
        let dir = std::env::temp_dir().join("dql_engine_save_load");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE foobar (id STRING HASH KEY);
                 INSERT INTO foobar (id, foo) VALUES ('a', 1), ('b', 2);
                 CREATE TABLE destination (id STRING HASH KEY)",
            )
            .unwrap();

        for name in ["out.json", "out.json.gz", "out.csv", "out.csv.gz"] {
            let path = dir.join(name);
            let saved = engine
                .execute(&format!("SCAN * FROM foobar SAVE '{}'", path.display()))
                .unwrap();
            assert_eq!(saved, StatementResult::Affected(2), "{name}");

            engine.execute("DELETE FROM destination").ok();
            engine
                .execute(&format!("LOAD '{}' INTO destination", path.display()))
                .unwrap();
            let source = engine.execute("SCAN * FROM foobar").unwrap();
            let dest = engine.execute("SCAN * FROM destination").unwrap();
            match (source, dest) {
                (StatementResult::Items(mut left), StatementResult::Items(mut right)) => {
                    left.sort_by(|a, b| {
                        format!("{:?}", a.get("id")).cmp(&format!("{:?}", b.get("id")))
                    });
                    right.sort_by(|a, b| {
                        format!("{:?}", a.get("id")).cmp(&format!("{:?}", b.get("id")))
                    });
                    assert_eq!(left, right, "{name}");
                }
                other => panic!("unexpected results for {name}: {other:?}"),
            }
        }
    }

    #[test]
    fn save_checks_the_path_before_reading() {
        let dir = std::env::temp_dir().join("dql_engine_save_preflight");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing").join("out.json");
        let existing = dir.join("kept.json");
        std::fs::write(&existing, "keep").unwrap();

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY);
                 INSERT INTO t (id) VALUES ('a')",
            )
            .unwrap();

        let err = engine
            .execute(&format!(
                "EXPLAIN SCAN * FROM t SAVE '{}'",
                missing.display()
            ))
            .unwrap_err();
        assert!(
            err.to_string().contains("No such file or directory"),
            "{err}"
        );
        assert!(!missing.exists());
        assert!(!dir.join("missing").exists());

        let err = engine
            .execute(&format!("SELECT * FROM t SAVE '{}'", missing.display()))
            .unwrap_err();
        assert!(
            err.to_string().contains("No such file or directory"),
            "{err}"
        );

        let err = engine
            .execute(&format!(
                "SCAN * FROM missing_table SAVE '{}'",
                existing.display()
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "keep");

        let pickle = dir.join("archive.p");
        let err = engine
            .execute(&format!("SCAN * FROM t SAVE '{}'", pickle.display()))
            .unwrap_err();
        assert!(err.to_string().contains("pickle"), "{err}");
        assert!(!pickle.exists());
    }

    #[test]
    fn save_create_parents_makes_directories_when_the_write_happens() {
        let dir = std::env::temp_dir().join("dql_engine_save_create_parents");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let nested = dir.join("exports").join("deep").join("out.json");
        let blocked = dir.join("not-a-dir");
        std::fs::write(&blocked, "file").unwrap();
        let blocked_target = blocked.join("out.json");

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY);
                 INSERT INTO t (id, name) VALUES ('a', 'alpha')",
            )
            .unwrap();

        let err = engine
            .execute(&format!(
                "SCAN * FROM missing_table SAVE '{}' CREATE PARENTS",
                nested.display()
            ))
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        assert!(!dir.join("exports").exists());

        let err = engine
            .execute(&format!(
                "EXPLAIN SCAN * FROM t SAVE '{}' CREATE PARENTS",
                blocked_target.display()
            ))
            .unwrap_err();
        assert!(
            err.to_string().contains("directory") || err.to_string().contains("Not a directory"),
            "{err}"
        );
        assert!(blocked.is_file());
        assert!(!blocked_target.exists());

        let saved = engine
            .execute(&format!(
                "SCAN * FROM t SAVE '{}' CREATE PARENTS",
                nested.display()
            ))
            .unwrap();
        assert_eq!(saved, StatementResult::Affected(1));
        let text = std::fs::read_to_string(&nested).unwrap();
        assert!(text.contains("alpha"), "{text}");
    }

    #[test]
    fn update_modifies_matching_items() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY, score NUMBER);
                 INSERT INTO t (id, score) VALUES ('a', 1), ('b', 2);
                 UPDATE t SET score = 3 WHERE id = 'b'",
            )
            .unwrap();
        let result = engine.execute("SCAN * FROM t WHERE id = 'b'").unwrap();
        match result {
            StatementResult::Items(items) => {
                assert_eq!(items[0].get("score"), Some(&Value::Number("3".to_string())));
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn bare_desc_on_scan_without_order_by_errors() {
        let mut engine = Engine::new(MemoryBackend::new()).with_allow_select_scan(true);
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY, score NUMBER)")
            .unwrap();
        let err = engine.execute("SCAN * FROM t DESC").unwrap_err();
        assert!(
            err.to_string().contains("ORDER BY"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn query_desc_uses_range_key_order() {
        let mut engine = Engine::new(MemoryBackend::new());
        let result = engine
            .execute(
                "CREATE TABLE t (id STRING HASH KEY, score NUMBER RANGE KEY);
                 INSERT INTO t (id, score) VALUES ('a', 1), ('a', 3), ('a', 2);
                 SELECT * FROM t WHERE id = 'a' DESC",
            )
            .unwrap();
        match result {
            StatementResult::Items(items) => {
                let scores: Vec<_> = items
                    .iter()
                    .map(|item| item.get("score").cloned())
                    .collect();
                assert_eq!(
                    scores,
                    vec![
                        Some(Value::Number("3".to_string())),
                        Some(Value::Number("2".to_string())),
                        Some(Value::Number("1".to_string())),
                    ]
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
    }

    #[test]
    fn resolve_ordering_server_vs_client() {
        use dql_models::{Operation, ProjectionType, QueryIndex, QueryPlan};

        let index = QueryIndex {
            name: "TABLE".to_string(),
            is_global: true,
            hash_key: "id".to_string(),
            range_key: Some("bar".to_string()),
            projection: ProjectionType::All,
            projected_attributes: None,
        };
        let plan = QueryPlan {
            operation: Operation::Query,
            index: Some(index),
            key_condition: None,
            filter_condition: None,
            follow_up_batch_get: false,
        };

        let bare_desc = QueryOptions {
            descending: Some(true),
            ..QueryOptions::default()
        };
        let policy = resolve_ordering(&plan, &bare_desc).unwrap();
        assert_eq!(policy.scan_index_forward, Some(false));
        assert!(policy.client_order_by.is_none());

        let order_non_range = QueryOptions {
            order_by: Some(OrderBy {
                field: "baz".to_string(),
                descending: true,
            }),
            descending: Some(true),
            ..QueryOptions::default()
        };
        let policy = resolve_ordering(&plan, &order_non_range).unwrap();
        assert_eq!(policy.scan_index_forward, None);
        assert_eq!(
            policy.client_order_by,
            Some(OrderBy {
                field: "baz".to_string(),
                descending: true,
            })
        );

        let order_range = QueryOptions {
            order_by: Some(OrderBy {
                field: "bar".to_string(),
                descending: true,
            }),
            descending: Some(true),
            ..QueryOptions::default()
        };
        let policy = resolve_ordering(&plan, &order_range).unwrap();
        assert_eq!(policy.scan_index_forward, Some(false));
        assert!(policy.client_order_by.is_none());
    }

    #[test]
    fn insert_emits_chunked_write_progress() {
        use std::sync::{Arc, Mutex};

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY)")
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = Arc::clone(&seen);
        engine.progress().set(Some(Box::new(move |event| {
            seen_cb
                .lock()
                .unwrap()
                .push((event.done, event.total, event.phase));
        })));
        let mut values = Vec::new();
        for i in 0..30 {
            values.push(format!("('{i}')"));
        }
        let sql = format!("INSERT INTO t (id) VALUES {}", values.join(", "));
        let result = engine.execute(&sql).unwrap();
        assert_eq!(result, StatementResult::Affected(30));
        engine.progress().clear();
        let events = seen.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                (0, Some(30), "write".to_string()),
                (25, Some(30), "write".to_string()),
                (30, Some(30), "write".to_string()),
            ]
        );
    }

    #[test]
    fn insert_stops_when_cancel_is_requested() {
        use std::sync::{Arc, Mutex};

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE t (id STRING HASH KEY)")
            .unwrap();
        let cancel = engine.cancel().clone();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = Arc::clone(&seen);
        engine.progress().set(Some(Box::new(move |event| {
            seen_cb.lock().unwrap().push(event.done);
            if event.done >= 25 {
                cancel.request();
            }
        })));
        let mut values = Vec::new();
        for i in 0..60 {
            values.push(format!("('{i}')"));
        }
        let sql = format!("INSERT INTO t (id) VALUES {}", values.join(", "));
        let err = engine.execute(&sql).unwrap_err();
        assert!(matches!(err, EngineError::Cancelled));
        assert_eq!(err.to_string(), "Query stopped");
        engine.progress().clear();
        let events = seen.lock().unwrap().clone();
        assert!(events.contains(&25), "{events:?}");
        assert!(!events.contains(&60), "{events:?}");
    }

    #[test]
    fn refresh_reloads_only_cached_definitions() {
        use crate::table_cache::{CachedDefinition, CachedNameList, TableCacheStore};
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct MemStore {
            generation: std::sync::atomic::AtomicU64,
            names: Mutex<Option<CachedNameList>>,
            defs: Mutex<std::collections::BTreeMap<String, CachedDefinition>>,
        }

        impl TableCacheStore for MemStore {
            fn generation(&self) -> u64 {
                self.generation.load(std::sync::atomic::Ordering::Acquire)
            }

            fn refreshing(&self) -> bool {
                false
            }

            fn get_names(&self) -> Option<CachedNameList> {
                self.names.lock().expect("names").clone()
            }

            fn put_names(&self, names: &[String]) -> u64 {
                *self.names.lock().expect("names") = Some(CachedNameList {
                    saved_at_ms: 1,
                    names: names.to_vec(),
                });
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::Release)
            }

            fn forget_names(&self) {
                *self.names.lock().expect("names") = None;
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }

            fn get_definition(&self, name: &str) -> Option<CachedDefinition> {
                self.defs.lock().expect("defs").get(name).cloned()
            }

            fn put_definition(&self, meta: &TableMeta) -> u64 {
                self.defs.lock().expect("defs").insert(
                    meta.name.clone(),
                    CachedDefinition {
                        saved_at_ms: 1,
                        meta: meta.clone(),
                    },
                );
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::Release)
            }

            fn remove_definition(&self, name: &str) {
                self.defs.lock().expect("defs").remove(name);
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }

            fn definition_names(&self) -> Vec<String> {
                let mut names: Vec<_> = self.defs.lock().expect("defs").keys().cloned().collect();
                names.sort();
                names
            }

            fn clear(&self) {
                *self.names.lock().expect("names") = None;
                self.defs.lock().expect("defs").clear();
                self.generation
                    .fetch_add(1, std::sync::atomic::Ordering::Release);
            }
        }

        let store = Arc::new(MemStore::default());
        let mut engine = Engine::new(MemoryBackend::new());
        engine.set_table_cache(Some(store.clone()));
        engine
            .execute(
                "CREATE TABLE kept (id STRING HASH KEY);
                 CREATE TABLE other (n NUMBER HASH KEY)",
            )
            .unwrap();
        assert!(
            store.get_names().is_none(),
            "create does not invent a name list"
        );
        assert_eq!(
            store.definition_names(),
            vec!["kept".to_string(), "other".to_string()]
        );

        store.remove_definition("other");
        engine.set_table_cache(Some(store.clone()));
        let names = engine.cached_table_names(false).unwrap();
        assert_eq!(names, vec!["kept".to_string(), "other".to_string()]);
        assert!(engine.cached_definition("kept").is_some());
        assert!(engine.cached_definition("other").is_none());

        engine
            .execute("ALTER TABLE kept CREATE GLOBAL INDEX ('by-n', n NUMBER)")
            .unwrap();
        assert_eq!(engine.refresh_cached_definitions().unwrap(), 1);
        let kept = engine.cached_definition("kept").unwrap();
        assert!(kept.global_indexes.contains_key("by-n"));
        assert!(
            engine.cached_definition("other").is_none(),
            "refresh must not describe tables that were never cached"
        );
        engine.cached_table_names(true).unwrap();
        assert!(engine.cached_definition("other").is_none());

        engine
            .execute("ALTER TABLE kept SET THROUGHPUT (8, 9)")
            .unwrap();
        assert!(
            engine
                .cached_definition("kept")
                .unwrap()
                .throughput
                .is_none(),
            "an alter leaves the saved definition in place"
        );
        engine.execute("SHOW TABLES").unwrap();
        assert!(
            engine
                .cached_definition("kept")
                .unwrap()
                .throughput
                .is_some(),
            "SHOW reloads definitions that are already saved"
        );
        assert!(
            engine.cached_definition("other").is_none(),
            "SHOW must not describe tables that were never cached"
        );
        assert!(
            !engine.names_from_cache(),
            "SHOW reloads the table list instead of reusing it"
        );

        engine.clear_table_cache();
        assert!(store.get_names().is_none());
        assert!(store.definition_names().is_empty());
        assert!(engine.cached_definition("kept").is_none());
    }

    #[test]
    fn ls_lists_and_describes() {
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute("CREATE TABLE posts (id STRING HASH KEY);")
            .unwrap();
        engine
            .execute("CREATE TABLE nb_posts (id STRING HASH KEY);")
            .unwrap();
        let listed = engine.execute("LS;").unwrap();
        let StatementResult::Schema(text) = listed else {
            panic!("expected schema, got {listed:?}");
        };
        assert!(text.starts_with("Tables"), "{text}");
        assert!(text.contains("posts"), "{text}");
        assert!(text.contains("nb_posts"), "{text}");
        assert!(!text.contains("cache:"), "{text}");

        let one = engine.execute("ls posts;").unwrap();
        let StatementResult::Schema(text) = one else {
            panic!("expected schema, got {one:?}");
        };
        assert!(text.contains("Name: posts"), "{text}");
        assert!(text.contains("Hash Key: id"), "{text}");
        assert!(!text.contains("nb_posts"), "{text}");

        let err = engine.execute("ls missing;").unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");

        let glob = engine.execute("ls missing*;").unwrap();
        let StatementResult::Schema(text) = glob else {
            panic!("expected schema, got {glob:?}");
        };
        assert!(text.contains("Tables"), "{text}");
        assert!(!text.contains("Hash Key"), "{text}");
        assert!(!text.contains("posts"), "{text}");

        let fresh = engine.execute("ls posts refresh=True;").unwrap();
        let StatementResult::Schema(text) = fresh else {
            panic!("expected schema, got {fresh:?}");
        };
        assert!(text.contains("Hash Key: id"), "{text}");
    }

    #[test]
    fn a_granted_temp_table_cannot_change() {
        // Attack 08: rows written after the grant must not reach the agent.
        let dir = std::env::temp_dir().join(format!("dqlrs-frozen-grant-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stage = dir.join("stage.json");
        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(&format!(
                "CREATE TABLE src (id STRING HASH KEY);
                 INSERT INTO src (id) VALUES ('public'), ('secret');
                 CREATE TEMPTABLE t AS (SELECT * FROM src WHERE id = 'public');
                 GRANT MCP READ ON TEMPTABLE t;
                 SELECT * FROM src WHERE id = 'secret' SAVE '{}';",
                stage.display()
            ))
            .unwrap();
        for write in [
            "INSERT INTO t (id) VALUES ('added-after-grant')".to_string(),
            "UPDATE t SET note = 'x' WHERE id = 'public'".to_string(),
            "DELETE FROM t WHERE id = 'public'".to_string(),
            format!("LOAD '{}' INTO t", stage.display()),
        ] {
            let err = engine.execute(&write).unwrap_err().to_string();
            assert!(err.contains("granted to MCP"), "{write}: {err}");
            assert!(
                err.contains("REVOKE MCP READ ON TEMPTABLE t"),
                "{write}: {err}"
            );
        }
        let page = engine.read_granted_table("t", 10, 0, None).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(
            page.rows[0].get("id"),
            Some(&Value::String("public".to_string()))
        );

        // After a revoke the table is the person's to change again, and a new grant covers
        // what it holds then.
        engine.execute("REVOKE MCP READ ON TEMPTABLE t").unwrap();
        engine
            .execute("INSERT INTO t (id) VALUES ('added')")
            .unwrap();
        let regranted = status(engine.execute("GRANT MCP READ ON TEMPTABLE t").unwrap());
        assert!(regranted.contains("(2 rows)"), "{regranted}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_grants_follow_the_temp_table_not_the_name() {
        let dir = std::env::temp_dir().join(format!("dqlrs-mcp-grants-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("users.csv");
        std::fs::write(&csv, "id,name\na,Ada\n").unwrap();

        let mut engine = Engine::new(MemoryBackend::new());
        engine
            .execute(
                "CREATE TABLE orders (id STRING HASH KEY, status STRING);
                 INSERT INTO orders (id, status) VALUES ('1', 'late'), ('2', 'ok'), ('3', 'late');
                 CREATE TEMPTABLE late_orders AS (SCAN * FROM orders WHERE status = 'late');
                 CREATE TEMPTABLE all_orders AS (SCAN * FROM orders);",
            )
            .unwrap();
        engine
            .execute(&format!("CREATE LOCALTABLE users AS '{}'", csv.display()))
            .unwrap();

        let granted = status(
            engine
                .execute("GRANT MCP READ ON TEMPTABLE late_orders")
                .unwrap(),
        );
        assert!(
            granted.contains("Granted MCP read on temp table late_orders (2 rows)"),
            "{granted}"
        );
        let again = status(
            engine
                .execute("GRANT MCP READ ON TEMPTABLE late_orders")
                .unwrap(),
        );
        assert!(again.starts_with("Already granted MCP read"), "{again}");

        match engine.execute("SHOW MCP GRANTS").unwrap() {
            StatementResult::Items(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].get("table"),
                    Some(&Value::String("late_orders".to_string()))
                );
                assert_eq!(items[0].get("rows"), Some(&Value::Number("2".to_string())));
                let Value::String(columns) = items[0].get("columns").unwrap() else {
                    panic!("columns");
                };
                assert!(columns.contains("id STRING hash"), "{columns}");
                assert!(columns.contains("status STRING"), "{columns}");
                let Value::String(at) = items[0].get("granted_at").unwrap() else {
                    panic!("granted_at");
                };
                assert!(at.contains('T') && at.ends_with('Z'), "{at}");
                let Value::String(query) = items[0].get("query").unwrap() else {
                    panic!("query");
                };
                assert!(query.contains("status"), "{query}");
            }
            other => panic!("expected items, got {other:?}"),
        }

        let page = engine
            .read_granted_table("late_orders", 1, 0, None)
            .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.offset, 0);
        assert_eq!(page.next_offset, Some(1));
        let next = engine
            .read_granted_table("late_orders", 1, 1, None)
            .unwrap();
        assert_eq!(next.rows.len(), 1);
        assert_eq!(next.next_offset, None);
        let projected = engine
            .read_granted_table("late_orders", 100, 0, Some(&["status".to_string()]))
            .unwrap();
        assert!(!projected.rows[0].contains_key("id"));
        assert!(projected.rows[0].contains_key("status"));
        let bounded = engine
            .read_granted_table("late_orders", 1001, 0, None)
            .unwrap_err();
        assert!(bounded.to_string().contains("1 to 1000"), "{bounded}");

        let dynamo = engine
            .execute("GRANT MCP READ ON TEMPTABLE orders")
            .unwrap_err();
        assert!(
            dynamo.to_string().contains("is a DynamoDB table"),
            "{dynamo}"
        );
        let local = engine
            .execute("GRANT MCP READ ON TEMPTABLE users")
            .unwrap_err();
        assert!(local.to_string().contains("is a local table"), "{local}");
        let missing = engine
            .execute("GRANT MCP READ ON TEMPTABLE missing")
            .unwrap_err();
        assert!(
            missing
                .to_string()
                .contains("No temp table named 'missing'"),
            "{missing}"
        );

        let revoked = status(
            engine
                .execute("REVOKE MCP READ ON TEMPTABLE late_orders")
                .unwrap(),
        );
        assert_eq!(revoked, "Revoked MCP read on temp table late_orders.");
        let absent = status(
            engine
                .execute("REVOKE MCP READ ON TEMPTABLE late_orders")
                .unwrap(),
        );
        assert!(absent.contains("was not granted"), "{absent}");
        let unread = engine
            .read_granted_table("late_orders", 10, 0, None)
            .unwrap_err();
        assert!(unread.to_string().contains("is not granted"), "{unread}");

        engine
            .execute("GRANT MCP READ ON TEMPTABLE late_orders, all_orders")
            .unwrap();
        let all = status(engine.execute("REVOKE MCP READ ALL").unwrap());
        assert_eq!(all, "Revoked MCP read on 2 temp tables.");
        assert_eq!(
            status(engine.execute("REVOKE MCP READ ALL").unwrap()),
            "No MCP grants."
        );
        match engine.execute("SHOW MCP GRANTS").unwrap() {
            StatementResult::ItemsWithNote { items, note } => {
                assert!(items.is_empty());
                assert_eq!(note, "No MCP grants.");
            }
            other => panic!("expected an empty note, got {other:?}"),
        }

        engine
            .execute("GRANT MCP READ ON TEMPTABLE late_orders")
            .unwrap();
        engine.execute("DROP TEMPTABLE late_orders").unwrap();
        assert!(!engine.temp_table_granted("late_orders"));
        engine
            .execute("CREATE TEMPTABLE late_orders AS (SCAN * FROM orders WHERE status = 'late')")
            .unwrap();
        assert!(!engine.temp_table_granted("late_orders"));
        let dropped = engine
            .read_granted_table("late_orders", 10, 0, None)
            .unwrap_err();
        assert!(dropped.to_string().contains("is not granted"), "{dropped}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn status(result: StatementResult) -> String {
        match result {
            StatementResult::Status(text) => text,
            other => panic!("expected status, got {other:?}"),
        }
    }
}
