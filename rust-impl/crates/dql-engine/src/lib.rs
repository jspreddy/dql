mod aws;
mod cancel;
#[cfg(feature = "cloudwatch")]
mod cloudwatch;
mod convert;
mod engine;
mod file_base;
mod file_io;
pub mod fragment;
mod help;
pub mod json_util;
mod memory;
mod progress;
mod query_context;
mod table_cache;
mod table_match;
mod table_text;
mod throttle;
mod virtual_tables;

pub use fragment::FragmentEngine;
pub use help::{help_page, topic_help, HelpBlock, HelpPage};

pub use throttle::RateLimit;

pub use aws::{CallerIdentity, SdkBackend, SdkConfig};
pub use cancel::CancelFlag;
pub use engine::{age_phrase, Engine, LsReport, LsRow};
pub use file_base::FileBase;
pub use file_io::load_tabular_file;
pub use memory::MemoryBackend;
pub use progress::{ProgressEvent, ProgressSink, WRITE_PROGRESS_CHUNK};
pub use query_context::{query_context_from_read, LastQueryContext};
pub use table_cache::{CachedDefinition, CachedNameList, SharedTableCache, TableCacheStore};
pub use table_match::{intelligent_like_matches, intelligent_matches, MatchTable};
pub use table_text::{format_table_description, format_table_summary};
pub use virtual_tables::{
    rfc3339_now, GrantColumn, GrantInfo, GrantedPage, LocalColumn, LocalDefinition,
    LocalDefinitionStore, TableKind,
};

use crate::json_util::{item_to_json, string_to_json};
use dql_parser::{AlterAction, Condition, OrderBy, QueryOptions, Selection, UpdateExpr};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

pub type Item = BTreeMap<String, dql_parser::Value>;
pub type InMemoryEngine = Engine<MemoryBackend>;

pub fn format_throughput(available: Option<f64>, used: Option<f64>) -> String {
    dql_models::format_throughput(available, used)
}

#[derive(Debug, Clone, PartialEq)]
pub enum StatementResult {
    None,
    Status(String),
    Affected(usize),
    Items(Vec<Item>),
    /// Rows plus a note. `SHOW TABLES` uses an empty note for the full list.
    /// `SHOW TABLES LIKE` uses this when nothing matched exactly.
    ItemsWithNote {
        items: Vec<Item>,
        note: String,
    },
    Schema(String),
    /// `HELP` or `HELP <topic>`.
    Help(HelpPage),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CapacityRecord {
    pub operation: String,
    pub table: String,
    pub read_units: f64,
    pub write_units: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackendResponse<T> {
    pub output: T,
    pub capacity: Option<CapacityRecord>,
    pub count: Option<usize>,
    pub updated_items: Option<Vec<Item>>,
}

impl<T> BackendResponse<T> {
    pub fn new(operation: &str, table: &str, output: T) -> Self {
        Self {
            output,
            capacity: Some(CapacityRecord {
                operation: operation.to_string(),
                table: table.to_string(),
                read_units: 0.0,
                write_units: 0.0,
            }),
            count: None,
            updated_items: None,
        }
    }
}

#[derive(Debug)]
pub enum EngineError {
    Parse(dql_parser::ParseError),
    Runtime(String),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOperation {
    Query,
    Scan,
    BatchGetKeys,
}

pub struct ReadRequest<'a> {
    pub operation: ReadOperation,
    pub index_name: Option<&'a str>,
    pub key_condition: Option<&'a Condition>,
    pub filter_condition: Option<&'a Condition>,
    pub condition: Option<&'a Condition>,
    pub selection: &'a Selection,
    pub options: &'a QueryOptions,
    pub consistent: bool,
    pub order_by: Option<&'a OrderBy>,
    /// When set, Query should use this as DynamoDB `ScanIndexForward` (`true` = ASC).
    pub scan_index_forward: Option<bool>,
    /// Range key of the planned index/table, used by memory backend for query ordering.
    pub range_key: Option<&'a str>,
    pub follow_up_batch_get: bool,
}

pub trait DynamoBackend {
    fn list_tables(&self) -> Result<Vec<String>, EngineError>;
    fn describe_table(&self, table: &str) -> Result<Option<dql_models::TableMeta>, EngineError>;
    fn create_table(
        &mut self,
        meta: dql_models::TableMeta,
        if_not_exists: bool,
    ) -> Result<BackendResponse<String>, EngineError>;
    fn delete_table(
        &mut self,
        table: &str,
        if_exists: bool,
    ) -> Result<BackendResponse<String>, EngineError>;
    fn batch_write(
        &mut self,
        table: &str,
        items: Vec<Item>,
    ) -> Result<BackendResponse<usize>, EngineError>;
    fn execute_read(
        &self,
        table: &str,
        request: &ReadRequest<'_>,
    ) -> Result<BackendResponse<Vec<Item>>, EngineError>;
    fn batch_get_keys(
        &self,
        table: &str,
        keys: &[Item],
        consistent: bool,
    ) -> Result<BackendResponse<Vec<Item>>, EngineError>;
    fn delete_by_keys(
        &mut self,
        table: &str,
        keys: &[Item],
        condition: Option<&Condition>,
    ) -> Result<BackendResponse<usize>, EngineError>;
    fn update_by_keys(
        &mut self,
        table: &str,
        keys: &[Item],
        update: &UpdateExpr,
        condition: Option<&Condition>,
        return_items: bool,
    ) -> Result<BackendResponse<usize>, EngineError>;
    fn delete_matching(
        &mut self,
        table: &str,
        condition: Option<&Condition>,
        plan: Option<&dql_models::QueryPlan>,
        options: &QueryOptions,
    ) -> Result<BackendResponse<usize>, EngineError>;
    fn update_matching(
        &mut self,
        table: &str,
        update: &UpdateExpr,
        condition: Option<&Condition>,
        return_items: bool,
    ) -> Result<BackendResponse<usize>, EngineError>;
    fn alter_table(
        &mut self,
        table: &str,
        action: &AlterAction,
    ) -> Result<BackendResponse<String>, EngineError>;
    fn table_item_count(&self, table: &str) -> usize {
        let _ = table;
        0
    }
    /// About how many items the table holds, or the index named by `index`, or None when the
    /// backend can't tell. DynamoDB refreshes this about every six hours, so it is a size
    /// estimate, not a count.
    fn table_item_estimate(&self, table: &str, index: Option<&str>) -> Option<u64> {
        let _ = (table, index);
        None
    }
    fn set_progress_sink(&mut self, sink: ProgressSink) {
        let _ = sink;
    }
    fn set_cancel_flag(&mut self, flag: CancelFlag) {
        let _ = flag;
    }

    /// Local DynamoDB and the in-memory backend have no CloudWatch metrics.
    fn is_local(&self) -> bool {
        true
    }

    /// Attach consumed-capacity metrics onto a described table. The default is a no-op.
    fn attach_consumed_metrics(&self, meta: &mut dql_models::TableMeta) -> Result<(), EngineError> {
        let _ = meta;
        Ok(())
    }
}

pub fn in_memory_engine() -> InMemoryEngine {
    Engine::new(MemoryBackend::new())
}

impl Default for InMemoryEngine {
    fn default() -> Self {
        in_memory_engine()
    }
}

impl StatementResult {
    pub fn to_json_lines(&self) -> String {
        match self {
            StatementResult::Items(items) | StatementResult::ItemsWithNote { items, .. } => {
                let mut output = String::new();
                for item in items {
                    output.push_str(&item_to_json(item, 0));
                    output.push('\n');
                }
                output
            }
            StatementResult::Affected(count) => format!("{count}\n"),
            StatementResult::Schema(schema) => string_to_json(schema),
            StatementResult::Help(page) => page.to_value().to_string() + "\n",
            StatementResult::Status(_) | StatementResult::None => String::new(),
        }
    }
}

impl fmt::Display for StatementResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StatementResult::None => Ok(()),
            StatementResult::Status(status) => writeln!(f, "{status}"),
            StatementResult::Affected(count) => writeln!(f, "{count} item(s) affected"),
            StatementResult::Items(items) => {
                for item in items {
                    writeln!(f, "{}", item_to_json(item, 0))?;
                }
                Ok(())
            }
            StatementResult::ItemsWithNote { items, note } => {
                writeln!(f, "{note}\n")?;
                for item in items {
                    writeln!(f, "{}", item_to_json(item, 0))?;
                }
                Ok(())
            }
            StatementResult::Schema(schema) => writeln!(f, "{schema}"),
            StatementResult::Help(page) => writeln!(f, "{}", page.plain()),
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Parse(err) => write!(f, "{err}"),
            EngineError::Runtime(message) => write!(f, "{message}"),
            EngineError::Cancelled => write!(f, "Query stopped"),
        }
    }
}

impl Error for EngineError {}

impl From<dql_parser::ParseError> for EngineError {
    fn from(value: dql_parser::ParseError) -> Self {
        EngineError::Parse(value)
    }
}
