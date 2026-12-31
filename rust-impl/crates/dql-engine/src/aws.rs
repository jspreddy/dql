use crate::convert::{
    attributes_to_item, build_create_table_input, expression_values_to_attributes,
    item_to_attributes, keys_in_to_items, table_meta_from_description,
};
use crate::throttle::RateLimit;
use crate::{
    BackendResponse, CancelFlag, CapacityRecord, DynamoBackend, EngineError, Item, ProgressSink,
    ReadOperation, ReadRequest,
};
use aws_sdk_dynamodb::error::ProvideErrorMetadata;
use aws_sdk_dynamodb::types::{
    BillingMode as AwsBillingMode, GlobalSecondaryIndexUpdate, KeySchemaElement,
    KeyType as AwsKeyType, Projection, ProjectionType, ProvisionedThroughput,
    ReturnConsumedCapacity, ReturnValue, Select, WriteRequest,
};
use aws_sdk_dynamodb::Client;
use dql_expr::{
    render_condition, render_projection, render_update, renumber_rendered_expression,
    shift_rendered_expression, RenderedExpression, Visitor,
};
use dql_models::{TableMeta, TableStatus};
use dql_parser::{AlterAction, Condition, QueryOptions, Selection, UpdateExpr};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use tokio::runtime::Runtime;

const BATCH_WRITE_CHUNK: usize = 25;
const BATCH_GET_CHUNK: usize = 100;

/// Account, ARN, and user id from `sts get-caller-identity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerIdentity {
    pub account: String,
    pub arn: String,
    pub user_id: String,
}

#[derive(Debug, Clone)]
pub struct SdkConfig {
    pub region: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
}

impl SdkConfig {
    pub fn local(region: impl Into<String>, host: impl Into<String>, port: u16) -> Self {
        Self {
            region: region.into(),
            host: Some(host.into()),
            port: Some(port),
            access_key: Some("test".to_string()),
            secret_key: Some("test".to_string()),
        }
    }

    /// Live AWS endpoint using the default credential chain.
    pub fn aws(region: impl Into<String>) -> Self {
        Self {
            region: region.into(),
            host: None,
            port: None,
            access_key: None,
            secret_key: None,
        }
    }
}

pub struct SdkBackend {
    client: Client,
    runtime: Runtime,
    cache: HashMap<String, TableMeta>,
    rate_limit: Option<RateLimit>,
    region: String,
    config: SdkConfig,
    progress: ProgressSink,
    cancel: CancelFlag,
}

impl SdkBackend {
    pub fn connect(config: SdkConfig) -> Result<Self, EngineError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        let region = config.region.clone();
        let client = runtime
            .block_on(async { build_client(config.clone()).await })
            .map_err(EngineError::Runtime)?;
        Ok(Self {
            client,
            runtime,
            cache: HashMap::new(),
            rate_limit: None,
            region,
            config,
            progress: ProgressSink::default(),
            cancel: CancelFlag::default(),
        })
    }

    pub fn region(&self) -> &str {
        &self.region
    }

    pub fn reconnect(&mut self, config: SdkConfig) -> Result<(), EngineError> {
        let client = self
            .runtime
            .block_on(async { build_client(config.clone()).await })
            .map_err(EngineError::Runtime)?;
        self.client = client;
        self.region = config.region.clone();
        self.config = config;
        self.cache.clear();
        Ok(())
    }

    pub fn session_identity(&self) -> Result<String, EngineError> {
        if self.config.host.is_some() {
            return Ok("local".to_string());
        }
        let identity = self.caller_identity()?;
        if !identity.arn.is_empty() {
            return Ok(identity.arn);
        }
        if !identity.user_id.is_empty() {
            return Ok(identity.user_id);
        }
        Ok("unknown".to_string())
    }

    /// `sts get-caller-identity` for a live AWS session.
    ///
    /// A local endpoint has no caller. The account, ARN, and user id are the
    /// fields that call returns.
    pub fn caller_identity(&self) -> Result<CallerIdentity, EngineError> {
        if self.config.host.is_some() {
            return Err(EngineError::Runtime(
                "local endpoint has no caller identity".to_string(),
            ));
        }
        let output = self
            .runtime
            .block_on(async {
                let sts_config = aws_config::defaults(aws_config::BehaviorVersion::latest())
                    .region(aws_config::Region::new(self.region.clone()))
                    .load()
                    .await;
                let sts = aws_sdk_sts::Client::new(&sts_config);
                sts.get_caller_identity().send().await
            })
            .map_err(|err| EngineError::Runtime(aws_error_text(&err)))?;
        Ok(CallerIdentity {
            account: output.account().unwrap_or("").to_string(),
            arn: output.arn().unwrap_or("").to_string(),
            user_id: output.user_id().unwrap_or("").to_string(),
        })
    }

    pub fn set_rate_limit(&mut self, read_per_second: f64, write_per_second: f64) {
        self.rate_limit = Some(RateLimit::new(read_per_second, write_per_second));
    }

    /// Attach CloudWatch consumed capacity metrics when the `cloudwatch` feature is enabled.
    pub fn attach_cloudwatch_metrics(&self, meta: &mut TableMeta) -> Result<(), EngineError> {
        #[cfg(feature = "cloudwatch")]
        {
            self.block_on(crate::cloudwatch::attach_metrics(&self.config, meta))
        }
        #[cfg(not(feature = "cloudwatch"))]
        {
            let _ = meta;
            Ok(())
        }
    }

    pub fn is_local(&self) -> bool {
        self.config.host.is_some()
    }

    pub fn sdk_config(&self) -> &SdkConfig {
        &self.config
    }

    fn block_on<F: std::future::Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    fn report_progress(&self, done: usize, total: Option<usize>, phase: &str) {
        self.progress
            .report(done as u64, total.map(|value| value as u64), phase);
    }

    /// Skip a one-page read (no bar that would sit indeterminate after the cell).
    /// Multi-page reads emit after each page; the last page sets total = fetched
    /// so clients can draw a completed bar instead of an endless spinner.
    fn report_read_page_progress(
        &self,
        page_index: usize,
        fetched: usize,
        more: bool,
        limit: Option<usize>,
    ) {
        if page_index == 0 && !more {
            return;
        }
        let total = if more { limit } else { Some(fetched) };
        self.report_progress(fetched, total, "read");
    }

    fn invalidate_cache(&mut self, table: &str) {
        self.cache.remove(table);
    }

    fn apply_throttle(&mut self, capacity: &CapacityRecord) -> Result<(), EngineError> {
        let Some(rate_limit) = self.rate_limit.as_mut() else {
            return Ok(());
        };
        let wait = rate_limit.on_capacity(capacity.read_units, capacity.write_units);
        self.cancel.sleep(wait)?;
        Ok(())
    }

    fn capacity_from(
        operation: &str,
        table: &str,
        read_units: f64,
        write_units: f64,
    ) -> CapacityRecord {
        CapacityRecord {
            operation: operation.to_string(),
            table: table.to_string(),
            read_units,
            write_units,
        }
    }

    /// An SDK error as dqlrs shows it. When nothing answered, it says where dqlrs looked.
    fn aws_error<E>(&self, err: E) -> EngineError
    where
        E: ProvideErrorMetadata + std::fmt::Display + std::fmt::Debug + std::error::Error,
    {
        if let Some(cause) = dispatch_cause(&err) {
            return EngineError::Runtime(unreachable_message(&self.config, &cause));
        }
        EngineError::Runtime(aws_error_text(&err))
    }

    fn aws_code_is<E>(err: &E, code: &str) -> bool
    where
        E: ProvideErrorMetadata + std::fmt::Display + std::fmt::Debug,
    {
        err.code() == Some(code)
            || err.message().is_some_and(|message| message.contains(code))
            || format!("{err:?}").contains(code)
    }

    fn aws_message_contains<E>(err: &E, needle: &str) -> bool
    where
        E: ProvideErrorMetadata + std::fmt::Display + std::fmt::Debug,
    {
        err.message()
            .is_some_and(|message| message.contains(needle))
            || format!("{err:?}").contains(needle)
    }

    /// CreateTable can return before DynamoDB Local's sqlite table exists.
    /// Describe until the table is ACTIVE so the next statement can use it.
    fn wait_until_table_ready(&self, name: &str) -> Result<(), EngineError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut last = format!("Table '{name}' not found");
        loop {
            match self.describe_table(name) {
                Ok(Some(meta)) if meta.status == TableStatus::Active => return Ok(()),
                Ok(Some(meta)) => {
                    last = format!("status is {:?}", meta.status);
                }
                Ok(None) => {
                    last = format!("Table '{name}' not found");
                }
                Err(err) => {
                    let text = err.to_string();
                    if !table_not_ready_yet(&text) {
                        return Err(err);
                    }
                    last = text;
                }
            }
            if std::time::Instant::now() >= deadline {
                return Err(EngineError::Runtime(format!(
                    "Table '{name}' was not ready after create: {last}"
                )));
            }
            self.cancel.sleep(Duration::from_millis(20))?;
        }
    }
}

fn table_not_ready_yet(message: &str) -> bool {
    let text = message.to_ascii_lowercase();
    text.contains("not found")
        || text.contains("resourcenotfound")
        || text.contains("non-existent table")
        || text.contains("no such table")
}

/// The SDK's "dispatch failure": no answer from the endpoint. Returns a short cause.
fn dispatch_cause<E>(err: &E) -> Option<String>
where
    E: ProvideErrorMetadata + std::fmt::Display + std::error::Error,
{
    if err.code().is_some() || err.message().is_some() || err.to_string() != "dispatch failure" {
        return None;
    }
    let mut chain = String::new();
    let mut source = err.source();
    while let Some(next) = source {
        chain.push_str(&next.to_string().to_ascii_lowercase());
        chain.push('\n');
        source = next.source();
    }
    Some(cause_label(&chain))
}

fn cause_label(chain: &str) -> String {
    if chain.contains("connection refused") || chain.contains("actively refused") {
        "connection refused".to_string()
    } else if chain.contains("timed out") || chain.contains("timeout") {
        "timed out".to_string()
    } else if chain.contains("dns")
        || chain.contains("failed to lookup")
        || chain.contains("name or service not known")
    {
        "host not found".to_string()
    } else {
        "no response".to_string()
    }
}

/// What a person or agent sees when DynamoDB did not answer.
fn unreachable_message(config: &SdkConfig, cause: &str) -> String {
    match config.host.as_deref() {
        Some(host) => format!(
            "DynamoDB is unreachable at http://{host}:{port} ({cause}). Start DynamoDB Local, or check -H and -p.",
            port = config.port.unwrap_or(8000),
        ),
        None => format!(
            "DynamoDB is unreachable in {region} ({cause}). Check the network connection.",
            region = config.region,
        ),
    }
}

fn aws_error_text<E>(err: &E) -> String
where
    E: ProvideErrorMetadata + std::fmt::Display,
{
    match (err.code(), err.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_string(),
        (None, Some(message)) => message.to_string(),
        (None, None) => err.to_string(),
    }
}

impl DynamoBackend for SdkBackend {
    fn list_tables(&self) -> Result<Vec<String>, EngineError> {
        self.block_on(async {
            let mut names = Vec::new();
            let mut last = None;
            loop {
                let mut request = self.client.list_tables();
                if let Some(last) = &last {
                    request = request.exclusive_start_table_name(last);
                }
                let response = request.send().await.map_err(|err| self.aws_error(err))?;
                names.extend(response.table_names().iter().cloned());
                last = response.last_evaluated_table_name().map(str::to_string);
                if last.is_none() {
                    break;
                }
            }
            Ok(names)
        })
    }

    fn describe_table(&self, table: &str) -> Result<Option<TableMeta>, EngineError> {
        if let Some(meta) = self.cache.get(table) {
            return Ok(Some(meta.clone()));
        }
        self.block_on(async {
            let response = self.client.describe_table().table_name(table).send().await;
            match response {
                Ok(output) => {
                    let description = output.table().ok_or_else(|| {
                        EngineError::Runtime("missing table description".to_string())
                    })?;
                    Ok(Some(table_meta_from_description(description)?))
                }
                Err(err) if Self::aws_code_is(&err, "ResourceNotFoundException") => Ok(None),
                Err(err) => Err(self.aws_error(err)),
            }
        })
    }

    fn create_table(
        &mut self,
        meta: TableMeta,
        if_not_exists: bool,
    ) -> Result<BackendResponse<String>, EngineError> {
        let name = meta.name.clone();
        let builder = build_create_table_input(&meta)?;
        let result = self.block_on(async { builder.send_with(&self.client).await });
        match result {
            Ok(_) => {
                self.invalidate_cache(&name);
                self.wait_until_table_ready(&name)?;
                Ok(BackendResponse::new(
                    "create_table",
                    &name,
                    format!("Created table '{name}'"),
                ))
            }
            Err(err) if if_not_exists && Self::aws_code_is(&err, "ResourceInUseException") => {
                Ok(BackendResponse::new(
                    "create_table",
                    &name,
                    format!("Table '{name}' already exists"),
                ))
            }
            Err(err) => Err(self.aws_error(err)),
        }
    }

    fn delete_table(
        &mut self,
        table: &str,
        if_exists: bool,
    ) -> Result<BackendResponse<String>, EngineError> {
        let result =
            self.block_on(async { self.client.delete_table().table_name(table).send().await });
        match result {
            Ok(_) => {
                self.invalidate_cache(table);
                Ok(BackendResponse::new(
                    "delete_table",
                    table,
                    format!("Dropped table '{table}'"),
                ))
            }
            Err(err) if if_exists && Self::aws_code_is(&err, "ResourceNotFoundException") => {
                Ok(BackendResponse::new(
                    "delete_table",
                    table,
                    format!("Table '{table}' did not exist"),
                ))
            }
            Err(err) => Err(self.aws_error(err)),
        }
    }

    fn batch_write(
        &mut self,
        table: &str,
        items: Vec<Item>,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let mut written = 0usize;
        let mut read_units = 0.0;
        let mut write_units = 0.0;
        for chunk in items.chunks(BATCH_WRITE_CHUNK) {
            let write_requests = chunk
                .iter()
                .map(|item| {
                    item_to_attributes(item).map(|attributes| {
                        WriteRequest::builder()
                            .put_request(
                                aws_sdk_dynamodb::types::PutRequest::builder()
                                    .set_item(Some(attributes))
                                    .build()
                                    .expect("valid put request"),
                            )
                            .build()
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut pending: HashMap<String, Vec<WriteRequest>> =
                HashMap::from([(table.to_string(), write_requests)]);
            while !pending.is_empty() {
                let response = self
                    .block_on(async {
                        self.client
                            .batch_write_item()
                            .set_request_items(Some(pending.clone()))
                            .return_consumed_capacity(ReturnConsumedCapacity::Total)
                            .send()
                            .await
                    })
                    .map_err(|err| self.aws_error(err))?;
                if let Some(capacity) = response.consumed_capacity().first() {
                    let (read, write) = write_call_units(capacity);
                    read_units += read;
                    write_units += write;
                }
                pending = response.unprocessed_items().cloned().unwrap_or_default();
                if !pending.is_empty() {
                    self.cancel.sleep(Duration::from_millis(100))?;
                }
            }
            written += chunk.len();
        }
        let capacity = Self::capacity_from("batch_write_item", table, read_units, write_units);
        self.apply_throttle(&capacity)?;
        Ok(BackendResponse {
            output: written,
            capacity: Some(capacity),
            count: None,
            updated_items: None,
        })
    }

    fn execute_read(
        &self,
        table: &str,
        request: &ReadRequest<'_>,
    ) -> Result<BackendResponse<Vec<Item>>, EngineError> {
        let rendered_filter = request
            .filter_condition
            .map(render_condition)
            .transpose()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        let rendered_key = request
            .key_condition
            .map(render_condition)
            .transpose()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        let mut fetched = match request.operation {
            ReadOperation::Query => self.query_items(
                table,
                request.index_name,
                rendered_key.as_ref(),
                rendered_filter.as_ref(),
                request,
            )?,
            ReadOperation::Scan => {
                self.scan_items(table, request.index_name, rendered_filter.as_ref(), request)?
            }
            ReadOperation::BatchGetKeys => {
                let keys_in = request.options.keys_in.as_ref().ok_or_else(|| {
                    EngineError::Runtime("batch get requires KEYS IN".to_string())
                })?;
                let meta = self
                    .describe_table(table)?
                    .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
                let keys = keys_in_to_items(&meta, keys_in)?;
                self.batch_get_items(table, &keys, request.consistent, Some(request.selection))?
            }
        };
        if request.follow_up_batch_get {
            let follow_up = self.batch_get_items(
                table,
                &fetched.items,
                request.consistent,
                Some(request.selection),
            )?;
            fetched.read_units += follow_up.read_units;
            fetched.items = follow_up.items;
        }
        let count = matches!(request.selection, Selection::CountAll).then_some(fetched.items.len());
        let op_name = match request.operation {
            ReadOperation::Query => "query",
            ReadOperation::Scan => "scan",
            ReadOperation::BatchGetKeys => "batch_get_item",
        };
        let mut response = BackendResponse::new(op_name, table, fetched.items);
        response.count = count;
        if let Some(capacity) = response.capacity.as_mut() {
            capacity.read_units = fetched.read_units;
        }
        Ok(response)
    }

    fn delete_matching(
        &mut self,
        table: &str,
        condition: Option<&Condition>,
        _plan: Option<&dql_models::QueryPlan>,
        _options: &QueryOptions,
    ) -> Result<BackendResponse<usize>, EngineError> {
        // The scan that finds the rows is part of the statement, so its units count too.
        let (keys, scan_units) = self.keys_for_condition(table, condition)?;
        let total = keys.len();
        self.report_progress(0, Some(total), "write");
        let mut deleted = 0usize;
        let mut read_units = scan_units;
        let mut write_units = 0.0;
        for key in keys {
            self.cancel.check()?;
            let response = self
                .block_on(async {
                    self.client
                        .delete_item()
                        .table_name(table)
                        .set_key(Some(key))
                        .return_consumed_capacity(ReturnConsumedCapacity::Total)
                        .send()
                        .await
                })
                .map_err(|err| self.aws_error(err))?;
            if let Some(capacity) = response.consumed_capacity() {
                let (read, write) = write_call_units(capacity);
                read_units += read;
                write_units += write;
            }
            deleted += 1;
            self.report_progress(deleted, Some(total), "write");
        }
        let capacity = Self::capacity_from("delete_item", table, read_units, write_units);
        self.apply_throttle(&capacity)?;
        Ok(BackendResponse {
            output: deleted,
            capacity: Some(capacity),
            count: None,
            updated_items: None,
        })
    }

    fn update_matching(
        &mut self,
        table: &str,
        update: &UpdateExpr,
        condition: Option<&Condition>,
        return_items: bool,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let rendered =
            render_update(update).map_err(|err| EngineError::Runtime(err.to_string()))?;
        let condition_expr = condition
            .map(render_condition)
            .transpose()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        // The scan that finds the rows is part of the statement, so its units count too.
        let (keys, scan_units) = self.keys_for_condition(table, condition)?;
        let total = keys.len();
        self.report_progress(0, Some(total), "write");
        let mut updated = 0usize;
        let mut read_units = scan_units;
        let mut write_units = 0.0;
        let mut updated_items = Vec::new();
        for key in keys {
            self.cancel.check()?;
            let response = self.send_update_item(
                table,
                key,
                &rendered,
                condition_expr.as_ref(),
                return_items,
            )?;
            if let Some(capacity) = response.consumed_capacity() {
                let (read, write) = write_call_units(capacity);
                read_units += read;
                write_units += write;
            }
            if return_items {
                if let Some(attributes) = response.attributes() {
                    updated_items.push(attributes_to_item(attributes)?);
                }
            }
            updated += 1;
            self.report_progress(updated, Some(total), "write");
        }
        let capacity = Self::capacity_from("update_item", table, read_units, write_units);
        self.apply_throttle(&capacity)?;
        Ok(BackendResponse {
            output: updated,
            capacity: Some(capacity),
            count: None,
            updated_items: return_items.then_some(updated_items),
        })
    }

    fn batch_get_keys(
        &self,
        table: &str,
        keys: &[Item],
        consistent: bool,
    ) -> Result<BackendResponse<Vec<Item>>, EngineError> {
        let fetched = self.batch_get_items(table, keys, consistent, None)?;
        let mut response = BackendResponse::new("batch_get_item", table, fetched.items);
        if let Some(capacity) = response.capacity.as_mut() {
            capacity.read_units = fetched.read_units;
        }
        Ok(response)
    }

    fn delete_by_keys(
        &mut self,
        table: &str,
        keys: &[Item],
        condition: Option<&Condition>,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let meta = self
            .describe_table(table)?
            .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
        let condition_expr = condition
            .map(render_condition)
            .transpose()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        let mut deleted = 0usize;
        let mut read_units = 0.0;
        let mut write_units = 0.0;
        for key_item in keys {
            self.cancel.check()?;
            let key = primary_key_from_meta(&meta, key_item)?;
            let mut request = self
                .client
                .delete_item()
                .table_name(table)
                .set_key(Some(key))
                .return_consumed_capacity(ReturnConsumedCapacity::Total);
            if let Some(condition_expr) = condition_expr.as_ref() {
                request = request.condition_expression(condition_expr.expression.clone());
                if let Some(names) = names_to_hash(condition_expr.attribute_names.clone()) {
                    request = request.set_expression_attribute_names(Some(names));
                }
                if let Some(values) =
                    nonempty_expression_values(condition_expr.expression_values.as_ref())?
                {
                    request = request.set_expression_attribute_values(Some(values));
                }
            }
            let response = self
                .block_on(async { request.send().await })
                .map_err(|err| self.aws_error(err))?;
            if let Some(capacity) = response.consumed_capacity() {
                let (read, write) = write_call_units(capacity);
                read_units += read;
                write_units += write;
            }
            deleted += 1;
            self.report_progress(deleted, Some(keys.len()), "write");
        }
        let capacity = Self::capacity_from("delete_item", table, read_units, write_units);
        self.apply_throttle(&capacity)?;
        Ok(BackendResponse {
            output: deleted,
            capacity: Some(capacity),
            count: None,
            updated_items: None,
        })
    }

    fn update_by_keys(
        &mut self,
        table: &str,
        keys: &[Item],
        update: &UpdateExpr,
        condition: Option<&Condition>,
        return_items: bool,
    ) -> Result<BackendResponse<usize>, EngineError> {
        let meta = self
            .describe_table(table)?
            .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
        let rendered =
            render_update(update).map_err(|err| EngineError::Runtime(err.to_string()))?;
        let condition_expr = condition
            .map(render_condition)
            .transpose()
            .map_err(|err| EngineError::Runtime(err.to_string()))?;
        let mut updated = 0usize;
        let mut read_units = 0.0;
        let mut write_units = 0.0;
        let mut updated_items = Vec::new();
        for key_item in keys {
            self.cancel.check()?;
            let key = primary_key_from_meta(&meta, key_item)?;
            let response = self.send_update_item(
                table,
                key,
                &rendered,
                condition_expr.as_ref(),
                return_items,
            )?;
            if let Some(capacity) = response.consumed_capacity() {
                let (read, write) = write_call_units(capacity);
                read_units += read;
                write_units += write;
            }
            if return_items {
                if let Some(attributes) = response.attributes() {
                    updated_items.push(attributes_to_item(attributes)?);
                }
            }
            updated += 1;
            self.report_progress(updated, Some(keys.len()), "write");
        }
        let capacity = Self::capacity_from("update_item", table, read_units, write_units);
        self.apply_throttle(&capacity)?;
        Ok(BackendResponse {
            output: updated,
            capacity: Some(capacity),
            count: None,
            updated_items: return_items.then_some(updated_items),
        })
    }

    fn alter_table(
        &mut self,
        table: &str,
        action: &AlterAction,
    ) -> Result<BackendResponse<String>, EngineError> {
        let message = match action {
            AlterAction::SetThroughput { index, throughput } => {
                let meta = self
                    .describe_table(table)?
                    .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
                let (read, write) = resolve_alter_throughput(throughput, &meta, index.as_deref())?;
                let mut request = self.client.update_table().table_name(table);
                if let Some(index_name) = index {
                    let provisioned = ProvisionedThroughput::builder()
                        .read_capacity_units(read)
                        .write_capacity_units(write)
                        .build()
                        .map_err(|err| EngineError::Runtime(err.to_string()))?;
                    request = request.global_secondary_index_updates(
                        GlobalSecondaryIndexUpdate::builder()
                            .update(
                                aws_sdk_dynamodb::types::UpdateGlobalSecondaryIndexAction::builder(
                                )
                                .index_name(index_name)
                                .provisioned_throughput(provisioned)
                                .build()
                                .map_err(|err| EngineError::Runtime(err.to_string()))?,
                            )
                            .build(),
                    );
                } else if read == 0 && write == 0 {
                    request = request.billing_mode(AwsBillingMode::PayPerRequest);
                } else {
                    let provisioned = ProvisionedThroughput::builder()
                        .read_capacity_units(read)
                        .write_capacity_units(write)
                        .build()
                        .map_err(|err| EngineError::Runtime(err.to_string()))?;
                    request = request
                        .billing_mode(AwsBillingMode::Provisioned)
                        .provisioned_throughput(provisioned);
                }
                self.block_on(async { request.send().await })
                    .map_err(|err| self.aws_error(err))?;
                format!(
                    "Updated throughput for {} on '{table}'",
                    index.as_deref().unwrap_or("table")
                )
            }
            AlterAction::DropIndex { name, if_exists } => {
                let delete = aws_sdk_dynamodb::types::DeleteGlobalSecondaryIndexAction::builder()
                    .index_name(name)
                    .build()
                    .map_err(|err| EngineError::Runtime(err.to_string()))?;
                let update = GlobalSecondaryIndexUpdate::builder().delete(delete).build();
                let result = self.block_on(async {
                    self.client
                        .update_table()
                        .table_name(table)
                        .global_secondary_index_updates(update)
                        .send()
                        .await
                });
                match result {
                    Ok(_) => format!("Dropped index '{name}' from '{table}'"),
                    Err(err)
                        if *if_exists
                            && (Self::aws_code_is(&err, "ResourceNotFoundException")
                                || Self::aws_message_contains(&err, "does not exist")) =>
                    {
                        format!("Index '{name}' did not exist on '{table}'")
                    }
                    Err(err) => return Err(self.aws_error(err)),
                }
            }
            AlterAction::CreateGlobalIndex {
                index,
                if_not_exists,
            } => {
                let projection = match index.projection {
                    dql_parser::ProjectionKind::All => Projection::builder()
                        .projection_type(ProjectionType::All)
                        .build(),
                    dql_parser::ProjectionKind::Keys => Projection::builder()
                        .projection_type(ProjectionType::KeysOnly)
                        .build(),
                    dql_parser::ProjectionKind::Include => Projection::builder()
                        .projection_type(ProjectionType::Include)
                        .set_non_key_attributes(Some(index.includes.clone()))
                        .build(),
                };
                let mut key_schema = vec![KeySchemaElement::builder()
                    .attribute_name(index.hash_key.clone())
                    .key_type(AwsKeyType::Hash)
                    .build()
                    .map_err(|err| EngineError::Runtime(err.to_string()))?];
                if let Some(range_key) = &index.range_key {
                    key_schema.push(
                        KeySchemaElement::builder()
                            .attribute_name(range_key.clone())
                            .key_type(AwsKeyType::Range)
                            .build()
                            .map_err(|err| EngineError::Runtime(err.to_string()))?,
                    );
                }
                let mut create =
                    aws_sdk_dynamodb::types::CreateGlobalSecondaryIndexAction::builder()
                        .index_name(index.name.clone())
                        .set_key_schema(Some(key_schema))
                        .projection(projection);
                if let Some(throughput) = index.throughput.as_ref() {
                    let read = match &throughput.read {
                        dql_parser::Value::Number(value) => value
                            .parse::<i64>()
                            .map_err(|err| EngineError::Runtime(err.to_string()))?,
                        _ => {
                            return Err(EngineError::Runtime("invalid read throughput".to_string()))
                        }
                    };
                    let write = match &throughput.write {
                        dql_parser::Value::Number(value) => value
                            .parse::<i64>()
                            .map_err(|err| EngineError::Runtime(err.to_string()))?,
                        _ => {
                            return Err(EngineError::Runtime(
                                "invalid write throughput".to_string(),
                            ))
                        }
                    };
                    create = create.provisioned_throughput(
                        ProvisionedThroughput::builder()
                            .read_capacity_units(read)
                            .write_capacity_units(write)
                            .build()
                            .map_err(|err| EngineError::Runtime(err.to_string()))?,
                    );
                }
                let create = create
                    .build()
                    .map_err(|err| EngineError::Runtime(err.to_string()))?;
                let update = GlobalSecondaryIndexUpdate::builder().create(create).build();
                let result = self.block_on(async {
                    self.client
                        .update_table()
                        .table_name(table)
                        .global_secondary_index_updates(update)
                        .send()
                        .await
                });
                match result {
                    Ok(_) => format!("Created global index '{}' on '{table}'", index.name),
                    Err(err)
                        if *if_not_exists
                            && (Self::aws_code_is(&err, "ResourceInUseException")
                                || Self::aws_message_contains(&err, "already exists")) =>
                    {
                        format!("Index '{}' already exists on '{table}'", index.name)
                    }
                    Err(err) => return Err(self.aws_error(err)),
                }
            }
        };
        self.invalidate_cache(table);
        Ok(BackendResponse::new("update_table", table, message))
    }

    fn set_progress_sink(&mut self, sink: ProgressSink) {
        self.progress = sink;
    }

    fn set_cancel_flag(&mut self, flag: CancelFlag) {
        self.cancel = flag;
    }

    fn is_local(&self) -> bool {
        SdkBackend::is_local(self)
    }

    /// DescribeTable's ItemCount for the table, or for the global or local index named by
    /// `index`. It is asked fresh, past the description cache, since a cached definition may be
    /// days old. DescribeTable costs no read capacity. An index it doesn't list gives None.
    fn table_item_estimate(&self, table: &str, index: Option<&str>) -> Option<u64> {
        self.block_on(async {
            let output = self
                .client
                .describe_table()
                .table_name(table)
                .send()
                .await
                .ok()?;
            let description = output.table()?;
            let count = match index {
                None => description.item_count()?,
                Some(name) => description
                    .global_secondary_indexes()
                    .iter()
                    .find(|gsi| gsi.index_name() == Some(name))
                    .and_then(|gsi| gsi.item_count())
                    .or_else(|| {
                        description
                            .local_secondary_indexes()
                            .iter()
                            .find(|lsi| lsi.index_name() == Some(name))
                            .and_then(|lsi| lsi.item_count())
                    })?,
            };
            u64::try_from(count).ok()
        })
    }

    fn attach_consumed_metrics(&self, meta: &mut TableMeta) -> Result<(), EngineError> {
        self.attach_cloudwatch_metrics(meta)
    }
}

struct ReadFetch {
    items: Vec<Item>,
    read_units: f64,
}

/// Read and write units of a write call (PutItem, BatchWriteItem, UpdateItem, DeleteItem).
///
/// With `ReturnConsumedCapacity::Total`, DynamoDB reports only `CapacityUnits`, which for a
/// write call are write units. A response that splits read and write units is used as given.
fn write_call_units(capacity: &aws_sdk_dynamodb::types::ConsumedCapacity) -> (f64, f64) {
    match (
        capacity.read_capacity_units(),
        capacity.write_capacity_units(),
    ) {
        (None, None) => (0.0, capacity.capacity_units().unwrap_or(0.0)),
        (read, write) => (read.unwrap_or(0.0), write.unwrap_or(0.0)),
    }
}

fn consumed_units(capacity: Option<&aws_sdk_dynamodb::types::ConsumedCapacity>) -> f64 {
    capacity
        .and_then(|capacity| capacity.capacity_units())
        .unwrap_or(0.0)
}

impl SdkBackend {
    fn send_update_item(
        &self,
        table: &str,
        key: HashMap<String, aws_sdk_dynamodb::types::AttributeValue>,
        rendered: &RenderedExpression,
        condition_expr: Option<&RenderedExpression>,
        return_items: bool,
    ) -> Result<aws_sdk_dynamodb::operation::update_item::UpdateItemOutput, EngineError> {
        let mut request = self
            .client
            .update_item()
            .table_name(table)
            .set_key(Some(key))
            .update_expression(rendered.expression.clone())
            .return_consumed_capacity(ReturnConsumedCapacity::Total)
            .return_values(if return_items {
                ReturnValue::AllNew
            } else {
                ReturnValue::None
            });
        if let Some(names) = rendered.attribute_names.clone() {
            request = request.set_expression_attribute_names(names_to_hash(Some(names)));
        }
        if let Some(values) = rendered.expression_values.clone() {
            request = request
                .set_expression_attribute_values(Some(expression_values_to_attributes(&values)?));
        }
        if let Some(condition_expr) = condition_expr {
            let condition_expr = renumber_rendered_expression(condition_expr, rendered);
            request = request
                .condition_expression(condition_expr.expression.clone())
                .set_expression_attribute_names(merge_names(
                    rendered.attribute_names.as_ref(),
                    condition_expr.attribute_names.as_ref(),
                ))
                .set_expression_attribute_values(merge_values(
                    rendered.expression_values.as_ref(),
                    condition_expr.expression_values.as_ref(),
                )?);
        }
        self.block_on(async { request.send().await })
            .map_err(|err| self.aws_error(err))
    }

    /// Keys of the rows that match `condition`, from a scan, and the scan's read units.
    fn keys_for_condition(
        &self,
        table: &str,
        condition: Option<&Condition>,
    ) -> Result<
        (
            Vec<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>>,
            f64,
        ),
        EngineError,
    > {
        let request = ReadRequest {
            operation: ReadOperation::Scan,
            index_name: None,
            key_condition: None,
            filter_condition: condition,
            condition,
            selection: &Selection::All,
            options: &QueryOptions::default(),
            consistent: false,
            order_by: None,
            scan_index_forward: None,
            range_key: None,
            follow_up_batch_get: false,
        };
        let response = self.execute_read(table, &request)?;
        let read_units = response
            .capacity
            .as_ref()
            .map_or(0.0, |capacity| capacity.read_units);
        let keys = response
            .output
            .iter()
            .map(|item| primary_key_attributes(table, item, self))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((keys, read_units))
    }

    fn query_items(
        &self,
        table: &str,
        index_name: Option<&str>,
        key_condition: Option<&RenderedExpression>,
        filter_condition: Option<&RenderedExpression>,
        request: &ReadRequest<'_>,
    ) -> Result<ReadFetch, EngineError> {
        let options = request.options;
        let is_count = matches!(request.selection, Selection::CountAll);
        let mut items = Vec::new();
        let mut read_units = 0.0;
        let mut last_key: Option<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>> = None;
        let item_limit = options.limit.unwrap_or(usize::MAX);
        let scan_limit = options.scan_limit.unwrap_or(usize::MAX);
        let mut scanned = 0usize;
        let mut total_count = 0usize;
        let mut page_index = 0usize;
        loop {
            self.cancel.check()?;
            let mut query = self
                .client
                .query()
                .table_name(table)
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .consistent_read(request.consistent);
            if is_count {
                query = query.select(Select::Count);
            }
            if let Some(index_name) = index_name {
                query = query.index_name(index_name);
            }
            if let Some(forward) = request.scan_index_forward {
                query = query.scan_index_forward(forward);
            }
            if let Some(key_condition) = key_condition {
                query = query.key_condition_expression(key_condition.expression.clone());
                if let Some(names) = names_to_hash(key_condition.attribute_names.clone()) {
                    query = query.set_expression_attribute_names(Some(names));
                }
                if let Some(values) =
                    nonempty_expression_values(key_condition.expression_values.as_ref())?
                {
                    query = query.set_expression_attribute_values(Some(values));
                }
            }
            let filter_condition = filter_condition.map(|filter| match key_condition {
                Some(key) => renumber_rendered_expression(filter, key),
                None => filter.clone(),
            });
            if let Some(filter_condition) = &filter_condition {
                query = query
                    .filter_expression(filter_condition.expression.clone())
                    .set_expression_attribute_names(merge_names(
                        key_condition.and_then(|expr| expr.attribute_names.as_ref()),
                        filter_condition.attribute_names.as_ref(),
                    ))
                    .set_expression_attribute_values(merge_values(
                        key_condition.and_then(|expr| expr.expression_values.as_ref()),
                        filter_condition.expression_values.as_ref(),
                    )?);
            }
            if let Some(rendered) = self.read_projection(table, request)? {
                let existing = [key_condition, filter_condition.as_ref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                let rendered = shift_rendered_expression(&rendered, &existing);
                query = query
                    .projection_expression(rendered.expression.clone())
                    .set_expression_attribute_names(merge_expression_names(
                        existing.iter().copied().chain(std::iter::once(&rendered)),
                    ));
            }
            if let Some(last_key) = &last_key {
                query = query.set_exclusive_start_key(Some(last_key.clone()));
            }
            let remaining =
                item_limit.saturating_sub(if is_count { total_count } else { items.len() });
            if remaining == 0 {
                break;
            }
            query = query.limit((remaining.min(100)) as i32);
            let response = self
                .block_on(async { query.send().await })
                .map_err(|err| self.aws_error(err))?;
            read_units += consumed_units(response.consumed_capacity());
            scanned += response.scanned_count() as usize;
            if is_count {
                total_count += response.count() as usize;
            } else {
                for item in response.items() {
                    items.push(attributes_to_item(item)?);
                    if items.len() >= item_limit {
                        break;
                    }
                }
            }
            last_key = response.last_evaluated_key().cloned();
            let fetched = if is_count { total_count } else { items.len() };
            let more = last_key.is_some() && fetched < item_limit && scanned < scan_limit;
            self.report_read_page_progress(page_index, fetched, more, options.limit);
            if !more {
                break;
            }
            page_index += 1;
        }
        if is_count {
            items = (0..total_count).map(|_| Item::new()).collect();
        }
        Ok(ReadFetch { items, read_units })
    }

    fn scan_items(
        &self,
        table: &str,
        index_name: Option<&str>,
        filter_condition: Option<&RenderedExpression>,
        request: &ReadRequest<'_>,
    ) -> Result<ReadFetch, EngineError> {
        let options = request.options;
        let is_count = matches!(request.selection, Selection::CountAll);
        let mut items = Vec::new();
        let mut read_units = 0.0;
        let mut last_key: Option<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>> = None;
        let item_limit = options.limit.unwrap_or(usize::MAX);
        let scan_limit = options.scan_limit.unwrap_or(usize::MAX);
        let mut scanned = 0usize;
        let mut total_count = 0usize;
        let mut page_index = 0usize;
        loop {
            self.cancel.check()?;
            let mut scan = self
                .client
                .scan()
                .table_name(table)
                .return_consumed_capacity(ReturnConsumedCapacity::Total)
                .consistent_read(request.consistent);
            if is_count {
                scan = scan.select(Select::Count);
            }
            if let Some(index_name) = index_name {
                scan = scan.index_name(index_name);
            }
            if let Some(filter_condition) = filter_condition {
                scan = scan.filter_expression(filter_condition.expression.clone());
                if let Some(names) = names_to_hash(filter_condition.attribute_names.clone()) {
                    scan = scan.set_expression_attribute_names(Some(names));
                }
                if let Some(values) =
                    nonempty_expression_values(filter_condition.expression_values.as_ref())?
                {
                    scan = scan.set_expression_attribute_values(Some(values));
                }
            }
            if let Some(rendered) = self.read_projection(table, request)? {
                let existing = filter_condition.into_iter().collect::<Vec<_>>();
                let rendered = shift_rendered_expression(&rendered, &existing);
                scan = scan
                    .projection_expression(rendered.expression.clone())
                    .set_expression_attribute_names(merge_expression_names(
                        existing.iter().copied().chain(std::iter::once(&rendered)),
                    ));
            }
            if let Some(last_key) = &last_key {
                scan = scan.set_exclusive_start_key(Some(last_key.clone()));
            }
            let remaining =
                item_limit.saturating_sub(if is_count { total_count } else { items.len() });
            if remaining == 0 {
                break;
            }
            scan = scan.limit((remaining.min(100)) as i32);
            let response = self
                .block_on(async { scan.send().await })
                .map_err(|err| self.aws_error(err))?;
            read_units += consumed_units(response.consumed_capacity());
            scanned += response.scanned_count() as usize;
            if is_count {
                total_count += response.count() as usize;
            } else {
                for item in response.items() {
                    items.push(attributes_to_item(item)?);
                    if items.len() >= item_limit {
                        break;
                    }
                }
            }
            last_key = response.last_evaluated_key().cloned();
            let fetched = if is_count { total_count } else { items.len() };
            let more = last_key.is_some() && fetched < item_limit && scanned < scan_limit;
            self.report_read_page_progress(page_index, fetched, more, options.limit);
            if !more {
                break;
            }
            page_index += 1;
        }
        if is_count {
            items = (0..total_count).map(|_| Item::new()).collect();
        }
        Ok(ReadFetch { items, read_units })
    }

    fn read_projection(
        &self,
        table: &str,
        request: &ReadRequest<'_>,
    ) -> Result<Option<RenderedExpression>, EngineError> {
        if matches!(request.selection, Selection::CountAll) {
            return Ok(None);
        }
        if request.follow_up_batch_get {
            let meta = self
                .describe_table(table)?
                .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
            return Ok(Some(render_field_list_projection(
                &meta.primary_key_attributes(),
            )));
        }
        match request.selection {
            Selection::Items(_) => {
                let rendered = render_projection(request.selection);
                Ok((!rendered.expression.is_empty()).then_some(rendered))
            }
            _ => Ok(None),
        }
    }

    fn batch_get_items(
        &self,
        table: &str,
        partial_items: &[Item],
        consistent: bool,
        selection: Option<&Selection>,
    ) -> Result<ReadFetch, EngineError> {
        let meta = self
            .describe_table(table)?
            .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
        let projection = selection.and_then(|selection| {
            let rendered = render_projection(selection);
            (!rendered.expression.is_empty()).then_some(rendered)
        });
        let mut results = Vec::new();
        let mut read_units = 0.0;
        for chunk in partial_items.chunks(BATCH_GET_CHUNK) {
            let keys = chunk
                .iter()
                .map(|item| primary_key_from_meta(&meta, item))
                .collect::<Result<Vec<_>, _>>()?;
            let mut keys_and_attributes = aws_sdk_dynamodb::types::KeysAndAttributes::builder()
                .set_keys(Some(keys))
                .consistent_read(consistent);
            if let Some(rendered) = &projection {
                keys_and_attributes = keys_and_attributes
                    .projection_expression(rendered.expression.clone())
                    .set_expression_attribute_names(names_to_hash(
                        rendered.attribute_names.clone(),
                    ));
            }
            let keys_and_attributes = keys_and_attributes
                .build()
                .map_err(|err| EngineError::Runtime(err.to_string()))?;
            let response = self
                .block_on(async {
                    self.client
                        .batch_get_item()
                        .request_items(table, keys_and_attributes)
                        .return_consumed_capacity(ReturnConsumedCapacity::Total)
                        .send()
                        .await
                })
                .map_err(|err| self.aws_error(err))?;
            read_units += response
                .consumed_capacity()
                .iter()
                .filter_map(|capacity| capacity.capacity_units())
                .sum::<f64>();
            if let Some(items) = response
                .responses()
                .and_then(|responses| responses.get(table))
            {
                for item in items {
                    results.push(attributes_to_item(item)?);
                }
            }
        }
        Ok(ReadFetch {
            items: results,
            read_units,
        })
    }
}

async fn build_client(config: SdkConfig) -> Result<Client, String> {
    let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .region(aws_config::Region::new(config.region.clone()));
    if let (Some(access_key), Some(secret_key)) = (&config.access_key, &config.secret_key) {
        loader = loader.credentials_provider(aws_credential_types::Credentials::new(
            access_key, secret_key, None, None, "dql",
        ));
    }
    let shared = loader.load().await;
    let mut builder = aws_sdk_dynamodb::config::Builder::from(&shared);
    if let Some(host) = config.host.as_deref() {
        let port = config.port.unwrap_or(8000);
        // `localhost` resolves to ::1 first. On WSL that address can sit until the caller
        // gives up, so DynamoDB Local is dialed on IPv4 with a short connect timeout.
        builder = builder
            .endpoint_url(format!("http://{}:{port}", dial_host(host)))
            .timeout_config(
                aws_sdk_dynamodb::config::timeout::TimeoutConfig::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .build(),
            );
    }
    Ok(Client::from_conf(builder.build()))
}

/// Address the HTTP client dials for a configured host.
fn dial_host(host: &str) -> &str {
    let trimmed = host.trim();
    let bare = trimmed.trim_matches(|ch: char| ch == '[' || ch == ']');
    if bare.eq_ignore_ascii_case("localhost") || bare == "::1" {
        "127.0.0.1"
    } else {
        trimmed
    }
}

fn resolve_alter_throughput(
    throughput: &dql_parser::Throughput,
    meta: &TableMeta,
    index: Option<&str>,
) -> Result<(i64, i64), EngineError> {
    let current = if let Some(index_name) = index {
        meta.global_indexes
            .get(index_name)
            .and_then(|index| index.throughput.as_ref())
    } else {
        meta.throughput.as_ref()
    };
    let read = resolve_alter_throughput_value(&throughput.read, current.map(|value| &value.read))?;
    let write =
        resolve_alter_throughput_value(&throughput.write, current.map(|value| &value.write))?;
    Ok((read, write))
}

fn resolve_alter_throughput_value(
    value: &dql_parser::Value,
    current: Option<&dql_parser::Value>,
) -> Result<i64, EngineError> {
    match value {
        dql_parser::Value::String(star) if star == "*" => current
            .and_then(|value| match value {
                dql_parser::Value::Number(number) => number.parse().ok(),
                _ => None,
            })
            .ok_or_else(|| EngineError::Runtime("missing throughput for '*'".to_string())),
        dql_parser::Value::Number(number) => number
            .parse::<i64>()
            .map_err(|err: std::num::ParseIntError| EngineError::Runtime(err.to_string())),
        _ => Err(EngineError::Runtime("invalid throughput value".to_string())),
    }
}

fn render_field_list_projection(fields: &[String]) -> RenderedExpression {
    let mut visitor = Visitor::with_default_reserved_words();
    let expression = fields
        .iter()
        .map(|field| visitor.get_field(field))
        .collect::<Vec<_>>()
        .join(", ");
    RenderedExpression {
        expression,
        attribute_names: visitor.attribute_names(),
        expression_values: visitor.expression_values(),
    }
}

fn primary_key_attributes(
    table: &str,
    item: &Item,
    backend: &SdkBackend,
) -> Result<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>, EngineError> {
    let meta = backend
        .describe_table(table)?
        .ok_or_else(|| EngineError::Runtime(format!("Table '{table}' not found")))?;
    primary_key_from_meta(&meta, item)
}

fn primary_key_from_meta(
    meta: &TableMeta,
    item: &Item,
) -> Result<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>, EngineError> {
    let mut key = HashMap::new();
    let hash = item
        .get(&meta.hash_key)
        .ok_or_else(|| EngineError::Runtime(format!("missing hash key '{}'", meta.hash_key)))?;
    key.insert(meta.hash_key.clone(), {
        let mut single = Item::new();
        single.insert(meta.hash_key.clone(), hash.clone());
        item_to_attributes(&single)?.remove(&meta.hash_key).unwrap()
    });
    if let Some(range_key) = &meta.range_key {
        let value = item
            .get(range_key)
            .ok_or_else(|| EngineError::Runtime(format!("missing range key '{range_key}'")))?;
        key.insert(range_key.clone(), {
            let mut single = Item::new();
            single.insert(range_key.clone(), value.clone());
            item_to_attributes(&single)?.remove(range_key).unwrap()
        });
    }
    Ok(key)
}

fn merge_names(
    left: Option<&BTreeMap<String, String>>,
    right: Option<&BTreeMap<String, String>>,
) -> Option<HashMap<String, String>> {
    match (left, right) {
        (None, None) => None,
        (Some(left), None) => Some(left.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        (None, Some(right)) => Some(right.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        (Some(left), Some(right)) => {
            let mut merged: HashMap<String, String> =
                left.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            merged.extend(right.iter().map(|(k, v)| (k.clone(), v.clone())));
            Some(merged)
        }
    }
}

fn merge_expression_names<'a>(
    parts: impl IntoIterator<Item = &'a RenderedExpression>,
) -> Option<HashMap<String, String>> {
    let mut merged = HashMap::new();
    for part in parts {
        if let Some(names) = &part.attribute_names {
            merged.extend(names.clone());
        }
    }
    (!merged.is_empty()).then_some(merged)
}

fn names_to_hash(names: Option<BTreeMap<String, String>>) -> Option<HashMap<String, String>> {
    names.map(|map| map.into_iter().collect())
}

fn nonempty_expression_values(
    values: Option<&BTreeMap<String, dql_expr::DynamoValue>>,
) -> Result<Option<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>>, EngineError> {
    match values {
        Some(map) if !map.is_empty() => expression_values_to_attributes(map).map(Some),
        _ => Ok(None),
    }
}

fn merge_values(
    left: Option<&BTreeMap<String, dql_expr::DynamoValue>>,
    right: Option<&BTreeMap<String, dql_expr::DynamoValue>>,
) -> Result<Option<HashMap<String, aws_sdk_dynamodb::types::AttributeValue>>, EngineError> {
    let merged = match (left, right) {
        (None, None) => return Ok(None),
        (Some(left), None) => left.clone(),
        (None, Some(right)) => right.clone(),
        (Some(left), Some(right)) => {
            let mut merged = left.clone();
            merged.extend(right.clone());
            merged
        }
    };
    if merged.is_empty() {
        Ok(None)
    } else {
        expression_values_to_attributes(&merged).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::{cause_label, dial_host, unreachable_message, write_call_units, SdkConfig};

    #[test]
    fn an_unreachable_endpoint_is_named_with_its_cause() {
        assert_eq!(
            cause_label("io error\nconnection refused (os error 111)\n"),
            "connection refused"
        );
        assert_eq!(cause_label("connect timed out\n"), "timed out");
        assert_eq!(
            cause_label("dns error: failed to lookup address information\n"),
            "host not found"
        );
        assert_eq!(cause_label("something else\n"), "no response");
        let local = SdkConfig::local("us-west-1", "localhost", 8000);
        assert_eq!(
            unreachable_message(&local, "connection refused"),
            "DynamoDB is unreachable at http://localhost:8000 (connection refused). Start DynamoDB Local, or check -H and -p."
        );
        let mut aws = SdkConfig::local("eu-west-1", "x", 1);
        aws.host = None;
        assert_eq!(
            unreachable_message(&aws, "timed out"),
            "DynamoDB is unreachable in eu-west-1 (timed out). Check the network connection."
        );
    }
    use aws_sdk_dynamodb::types::ConsumedCapacity;

    #[test]
    fn a_write_total_counts_as_write_units() {
        let total = ConsumedCapacity::builder().capacity_units(2.0).build();
        assert_eq!(write_call_units(&total), (0.0, 2.0));
        let split = ConsumedCapacity::builder()
            .capacity_units(3.0)
            .read_capacity_units(1.0)
            .write_capacity_units(2.0)
            .build();
        assert_eq!(write_call_units(&split), (1.0, 2.0));
        assert_eq!(
            write_call_units(&ConsumedCapacity::builder().build()),
            (0.0, 0.0)
        );
    }

    #[test]
    fn local_hosts_dial_ipv4() {
        assert_eq!(dial_host("localhost"), "127.0.0.1");
        assert_eq!(dial_host(" LocalHost "), "127.0.0.1");
        assert_eq!(dial_host("::1"), "127.0.0.1");
        assert_eq!(dial_host("[::1]"), "127.0.0.1");
        assert_eq!(dial_host("127.0.0.1"), "127.0.0.1");
        assert_eq!(dial_host("dynamodb.example"), "dynamodb.example");
    }
}
