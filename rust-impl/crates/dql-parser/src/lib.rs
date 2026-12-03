use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    message: String,
    offset: Option<usize>,
}

impl ParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            offset: None,
        }
    }

    fn at(message: impl Into<String>, offset: usize) -> Self {
        Self {
            message: message.into(),
            offset: Some(offset),
        }
    }

    pub fn location(&self) -> Option<usize> {
        self.offset
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeType {
    String,
    Number,
    Binary,
    Bool,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyType {
    Hash,
    Range,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub attr_type: AttributeType,
    pub key_type: Option<KeyType>,
    pub local_index: Option<LocalIndex>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionKind {
    All,
    Keys,
    Include,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalIndex {
    pub name: String,
    pub projection: ProjectionKind,
    pub includes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlobalIndex {
    pub name: String,
    pub projection: ProjectionKind,
    pub hash_key: String,
    pub hash_key_type: Option<AttributeType>,
    pub range_key: Option<String>,
    pub range_key_type: Option<AttributeType>,
    pub includes: Vec<String>,
    pub throughput: Option<Throughput>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Throughput {
    pub read: Value,
    pub write: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Binary(Vec<u8>),
    List(Vec<Value>),
    Set(Vec<Value>),
    Map(BTreeMap<String, Value>),
    Timestamp(TimestampExpr),
    Interval(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimestampExpr {
    Now,
    UtcNow,
    Parse {
        function: String,
        value: String,
    },
    Ms(Box<TimestampExpr>),
    AddInterval {
        base: Box<TimestampExpr>,
        interval: String,
    },
    SubInterval {
        base: Box<TimestampExpr>,
        interval: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    Compare {
        field: String,
        op: CompareOp,
        rhs: ConditionOperand,
    },
    Between {
        field: String,
        low: Value,
        high: Value,
    },
    In {
        field: String,
        values: Vec<Value>,
    },
    /// `(hash, range) IN ((a, 1), (b, 2))`: each tuple gives one value per field, in order.
    InTuples {
        fields: Vec<String>,
        tuples: Vec<Vec<Value>>,
    },
    Function {
        name: String,
        args: Vec<ConditionOperand>,
    },
    Size {
        field: String,
        op: CompareOp,
        value: Value,
    },
    AttributeType {
        field: String,
        ty: String,
    },
    And(Vec<Condition>),
    Or(Vec<Condition>),
    Not(Box<Condition>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConditionOperand {
    Field(String),
    Value(Value),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    All,
    CountAll,
    Items(Vec<SelectionItem>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionItem {
    pub expression: String,
    pub alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateExpr {
    pub clauses: Vec<UpdateClause>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateClause {
    pub kind: UpdateClauseKind,
    pub path: String,
    pub expression: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum UpdateClauseKind {
    Set,
    Add,
    Delete,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBy {
    pub field: String,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThrottleConfig {
    pub read_per_second: f64,
    pub write_per_second: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueryOptions {
    pub limit: Option<usize>,
    pub scan_limit: Option<usize>,
    pub using_index: Option<String>,
    pub keys_in: Option<Vec<Vec<Value>>>,
    pub consistent: bool,
    pub order_by: Option<OrderBy>,
    /// Bare `ASC` / `DESC` (Python `ordering`), or direction from `ORDER BY … ASC|DESC`.
    /// `None` means no explicit direction clause was present.
    pub descending: Option<bool>,
    pub throttle: Option<ThrottleConfig>,
    /// Optional `SAVE <filename>` target for SELECT/SCAN exports.
    pub save_file: Option<String>,
    /// `SAVE <filename> CREATE PARENTS` creates missing parent directories at write time.
    pub save_create_parents: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InsertForm {
    Values {
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
    },
    Keyword {
        rows: Vec<Vec<(String, Value)>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    CreateTable {
        if_not_exists: bool,
        name: String,
        attributes: Vec<Attribute>,
        throughput: Option<Throughput>,
        global_indexes: Vec<GlobalIndex>,
    },
    /// `CREATE LOCALTABLE name AS 'file.csv'`. The file is CSV or JSON.
    CreateLocalTable {
        if_not_exists: bool,
        name: String,
        path: String,
    },
    /// `CREATE TEMPTABLE name AS (SELECT ...)` or `AS (SCAN ...)`.
    CreateTempTable {
        if_not_exists: bool,
        name: String,
        /// Source text of the `SELECT` or `SCAN` inside the parentheses.
        query_text: String,
        query: Box<Statement>,
    },
    DropTable {
        if_exists: bool,
        name: String,
    },
    DropLocalTable {
        if_exists: bool,
        name: String,
    },
    DropTempTable {
        if_exists: bool,
        name: String,
    },
    Insert {
        table: String,
        form: InsertForm,
        throttle: Option<ThrottleConfig>,
    },
    Delete {
        table: String,
        condition: Option<Condition>,
        options: QueryOptions,
    },
    Update {
        table: String,
        update: UpdateExpr,
        condition: Option<Condition>,
        returns: Option<String>,
        options: QueryOptions,
    },
    Scan {
        table: String,
        selection: Selection,
        condition: Option<Condition>,
        options: QueryOptions,
        /// Inner equijoins, applied left to right, against in-memory tables.
        joins: Vec<EquiJoin>,
    },
    Select {
        table: String,
        selection: Selection,
        condition: Option<Condition>,
        options: QueryOptions,
        /// Inner equijoins, applied left to right, against in-memory tables.
        joins: Vec<EquiJoin>,
    },
    /// `WITH name AS (SELECT|SCAN ...), ... SELECT|SCAN ...`
    ///
    /// Each query runs once. Its rows stay in memory for this statement only
    /// and are not registered as a temp table.
    With {
        ctes: Vec<Cte>,
        body: Box<Statement>,
    },
    AlterTable {
        table: String,
        action: AlterAction,
    },
    DumpSchema {
        tables: Option<Vec<String>>,
    },
    /// `SHOW TABLES` or `SHOW TABLES LIKE 'pattern'`.
    /// `%` matches any sequence and `_` matches one character.
    ShowTables {
        like: Option<String>,
    },
    /// `DESCRIBE <table>` prints the same detail view as `ls` for one table.
    Describe {
        table: String,
    },
    /// `LS` lists tables. `LS <glob>` describes one match or lists several.
    /// `refresh`, `async`, and `metrics` are `name=value` options.
    Ls {
        pattern: Option<String>,
        refresh: bool,
        background: bool,
        metrics: bool,
    },
    /// `HELP` or `HELP <topic>`.
    Help {
        topic: Option<String>,
    },
    /// `GRANT MCP READ ON TEMPTABLE name [, name …]`.
    Grant {
        tables: Vec<String>,
    },
    /// `REVOKE MCP READ ON TEMPTABLE name [, name …]`, or `REVOKE MCP READ ALL`
    /// when `tables` is `None`.
    Revoke {
        tables: Option<Vec<String>>,
    },
    /// `SHOW MCP GRANTS`.
    ShowMcpGrants,
    Load {
        file: String,
        table: String,
    },
    Explain(Box<Statement>),
    Analyze(Box<Statement>),
}

/// One `name AS (SELECT|SCAN ...)` in a `WITH` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct Cte {
    pub name: String,
    /// Source text of the `SELECT` or `SCAN` inside the parentheses.
    pub query_text: String,
    pub query: Box<Statement>,
}

/// `JOIN other ON left.column = right.column`. Either side of `=` may name either table.
#[derive(Debug, Clone, PartialEq)]
pub struct EquiJoin {
    pub table: String,
    pub left_attr: String,
    pub right_attr: String,
    /// Earlier table that owns `left_attr` when the `ON` clause qualifies it.
    pub left_table: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlterAction {
    SetThroughput {
        index: Option<String>,
        throughput: Throughput,
    },
    DropIndex {
        name: String,
        if_exists: bool,
    },
    CreateGlobalIndex {
        index: GlobalIndex,
        if_not_exists: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum FragmentStatus {
    Incomplete,
    Complete(Vec<Statement>),
    Error(ParseError),
}

pub fn parse_script(input: &str) -> Result<Vec<Statement>, ParseError> {
    let (tokens, offsets) = tokenize(input)?;
    let mut parser = Parser::new(tokens, offsets, input);
    let mut statements = Vec::new();
    parser.consume_semicolons();
    while !parser.is_eof() {
        statements.push(parser.parse_statement()?);
        if parser.accept_symbol(';') {
            parser.consume_semicolons();
        } else if !parser.is_eof() {
            return Err(parser.error("expected ';' or end of input"));
        }
    }
    Ok(statements)
}

/// Byte ranges of the statements in a script, each ending after its `;` (the last may have
/// none). Text between statements, such as comments, belongs to the statement that follows.
///
/// Script text that lexes is split at the parser's own `;` tokens, so a range never holds more
/// or fewer statements than the parser sees. Text that does not lex (a half-typed statement)
/// falls back to a scanner with the lexer's rules for strings, escapes, and comments.
pub fn split_spans(input: &str) -> Vec<std::ops::Range<usize>> {
    let ends: Vec<usize> = match tokenize(input) {
        Ok((tokens, offsets)) => tokens
            .iter()
            .zip(offsets)
            .filter(|(token, _)| **token == Token::Symbol(';'))
            .map(|(_, offset)| offset + 1)
            .collect(),
        Err(_) => scan_semicolons(input),
    };
    let mut spans = Vec::new();
    let mut start = 0;
    for end in ends {
        spans.push(start..end);
        start = end;
    }
    if start < input.len() {
        spans.push(start..input.len());
    }
    spans
}

/// The byte offset after each `;` outside strings and comments, for text the lexer refuses.
/// A backslash in a string escapes the next character, as in `read_quoted`, and identifiers
/// (which may hold `-`) are read whole, as in `read_ident`.
fn scan_semicolons(input: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut chars = input.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        match ch {
            '-' if chars.peek().is_some_and(|(_, c)| *c == '-') => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '\'' | '"' => {
                while let Some((_, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == ch {
                        break;
                    }
                }
            }
            c if is_ident_start(c) => {
                while chars.peek().is_some_and(|(_, c)| is_ident_part(*c)) {
                    chars.next();
                }
            }
            ';' => ends.push(at + 1),
            _ => {}
        }
    }
    ends
}

pub fn parse_statement(input: &str) -> Result<Statement, ParseError> {
    let statements = parse_script(input)?;
    match statements.as_slice() {
        [statement] => Ok(statement.clone()),
        [] => Err(ParseError::new("expected a statement")),
        _ => Err(ParseError::new("expected exactly one statement")),
    }
}

pub fn parse_value(input: &str) -> Result<Value, ParseError> {
    let (tokens, offsets) = tokenize(input)?;
    let mut parser = Parser::new(tokens, offsets, input);
    let value = parser.parse_value()?;
    if parser.is_eof() {
        Ok(value)
    } else {
        Err(parser.error("unexpected trailing input"))
    }
}

pub fn parse_selection(input: &str) -> Result<Selection, ParseError> {
    let (tokens, offsets) = tokenize(input)?;
    let mut parser = Parser::new(tokens, offsets, input);
    let selection = parser.parse_selection_until(|parser| parser.is_eof())?;
    if parser.is_eof() {
        Ok(selection)
    } else {
        Err(parser.error("unexpected trailing input"))
    }
}

pub fn parse_update_expr(input: &str) -> Result<UpdateExpr, ParseError> {
    let (tokens, offsets) = tokenize(input)?;
    let mut parser = Parser::new(tokens, offsets, input);
    let update = parser.parse_update_expr_until(|parser| parser.is_eof())?;
    if parser.is_eof() {
        Ok(update)
    } else {
        Err(parser.error("unexpected trailing input"))
    }
}

pub fn parse_fragment(input: &str) -> FragmentStatus {
    if !input.contains(';') {
        return FragmentStatus::Incomplete;
    }
    match parse_script(input) {
        Ok(statements) => FragmentStatus::Complete(statements),
        Err(err) => FragmentStatus::Error(err),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Ident(String),
    Number(String),
    String(String),
    Binary(Vec<u8>),
    Symbol(char),
    Star,
}

fn tokenize(input: &str) -> Result<(Vec<Token>, Vec<usize>), ParseError> {
    let mut chars = input.char_indices().peekable();
    let mut tokens = Vec::new();
    let mut offsets = Vec::new();
    while let Some(&(start, ch)) = chars.peek() {
        match ch {
            c if c.is_whitespace() => {
                chars.next();
            }
            '-' => {
                chars.next();
                if chars.peek().is_some_and(|(_, c)| *c == '-') {
                    for (_, c) in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                } else if chars.peek().is_some_and(|(_, c)| c.is_ascii_digit()) {
                    let mut number = String::from("-");
                    read_number(&mut chars, &mut number);
                    offsets.push(start);
                    tokens.push(Token::Number(number));
                } else {
                    offsets.push(start);
                    tokens.push(Token::Symbol('-'));
                }
            }
            '\'' | '"' => {
                offsets.push(start);
                tokens.push(Token::String(read_quoted(&mut chars, start)?));
            }
            'b' | 'B' => {
                chars.next();
                if matches!(chars.peek().map(|(_, c)| *c), Some('"') | Some('\'')) {
                    offsets.push(start);
                    tokens.push(Token::Binary(read_quoted(&mut chars, start)?.into_bytes()));
                } else {
                    let mut ident = String::from(ch);
                    read_ident(&mut chars, &mut ident);
                    offsets.push(start);
                    tokens.push(Token::Ident(ident));
                }
            }
            c if c.is_ascii_digit() => {
                let mut number = String::new();
                read_number(&mut chars, &mut number);
                offsets.push(start);
                tokens.push(Token::Number(number));
            }
            '*' => {
                chars.next();
                offsets.push(start);
                tokens.push(Token::Star);
            }
            // `.` is also an identifier character, so `a.b.c` stays one ident.
            // A dot after `]` (`a[0].b`, `a[].b`) is a separate symbol.
            '(' | ')' | '[' | ']' | '{' | '}' | ',' | ':' | ';' | '=' | '<' | '>' | '!' | '+'
            | '/' | '?' | '.' => {
                chars.next();
                offsets.push(start);
                tokens.push(Token::Symbol(ch));
            }
            c if is_ident_start(c) => {
                let mut ident = String::new();
                chars.next();
                ident.push(c);
                read_ident(&mut chars, &mut ident);
                offsets.push(start);
                tokens.push(Token::Ident(ident));
            }
            _ => {
                return Err(ParseError::at(
                    format!("unexpected character '{ch}' while lexing"),
                    start,
                ))
            }
        }
    }
    Ok((tokens, offsets))
}

fn read_quoted(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    start: usize,
) -> Result<String, ParseError> {
    let (_, quote) = chars
        .next()
        .ok_or_else(|| ParseError::at("expected quote", start))?;
    let mut value = String::new();
    while let Some((_, ch)) = chars.next() {
        if ch == quote {
            return Ok(value);
        }
        if ch == '\\' {
            if let Some((_, escaped)) = chars.next() {
                value.push(escaped);
            }
        } else {
            value.push(ch);
        }
    }
    Err(ParseError::at("unterminated string literal", start))
}

fn read_number(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, number: &mut String) {
    while let Some(&(_, ch)) = chars.peek() {
        if ch.is_ascii_digit() || ch == '.' {
            number.push(ch);
            chars.next();
        } else {
            break;
        }
    }
}

fn read_ident(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, ident: &mut String) {
    while let Some(&(_, ch)) = chars.peek() {
        if is_ident_part(ch) {
            ident.push(ch);
            chars.next();
        } else {
            break;
        }
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_part(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.')
}

fn merge_query_options(mut base: QueryOptions, tail: QueryOptions) -> QueryOptions {
    if tail.limit.is_some() {
        base.limit = tail.limit;
    }
    if tail.scan_limit.is_some() {
        base.scan_limit = tail.scan_limit;
    }
    if tail.using_index.is_some() {
        base.using_index = tail.using_index;
    }
    if tail.keys_in.is_some() {
        base.keys_in = tail.keys_in;
    }
    if tail.order_by.is_some() {
        base.order_by = tail.order_by;
    }
    if tail.descending.is_some() {
        base.descending = tail.descending;
    }
    if tail.throttle.is_some() {
        base.throttle = tail.throttle;
    }
    if tail.save_file.is_some() {
        base.save_file = tail.save_file;
    }
    base.save_create_parents |= tail.save_create_parents;
    base.consistent |= tail.consistent;
    base
}

struct Parser<'a> {
    tokens: Vec<Token>,
    offsets: Vec<usize>,
    input: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: Vec<Token>, offsets: Vec<usize>, input: &'a str) -> Self {
        Self {
            tokens,
            offsets,
            input,
            pos: 0,
        }
    }

    fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("EXPLAIN") {
            return Ok(Statement::Explain(Box::new(self.parse_statement()?)));
        }
        if self.accept_keyword("ANALYZE") {
            return Ok(Statement::Analyze(Box::new(self.parse_statement()?)));
        }
        if self.accept_keyword("CREATE") {
            self.parse_create()
        } else if self.accept_keyword("DROP") {
            self.parse_drop()
        } else if self.accept_keyword("INSERT") {
            self.parse_insert()
        } else if self.accept_keyword("DELETE") {
            self.parse_delete()
        } else if self.accept_keyword("UPDATE") {
            self.parse_update()
        } else if self.accept_keyword("SCAN") {
            self.parse_scan()
        } else if self.accept_keyword("SELECT") {
            self.parse_select()
        } else if self.accept_keyword("WITH") {
            self.parse_with()
        } else if self.accept_keyword("ALTER") {
            self.parse_alter()
        } else if self.accept_keyword("DUMP") {
            self.parse_dump()
        } else if self.accept_keyword("LOAD") {
            self.parse_load()
        } else if self.accept_keyword("SHOW") {
            self.parse_show()
        } else if self.accept_keyword("GRANT") {
            self.parse_grant()
        } else if self.accept_keyword("REVOKE") {
            self.parse_revoke()
        } else if self.accept_keyword("ST") {
            self.parse_st()
        } else if self.accept_keyword("DESCRIBE") {
            self.parse_describe()
        } else if self.accept_keyword("LS") {
            self.parse_ls()
        } else if self.accept_keyword("HELP") {
            self.parse_help()
        } else {
            Err(self.error("expected a DQL statement"))
        }
    }

    fn parse_create(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("LOCALTABLE") {
            return self.parse_create_local_table();
        }
        if self.accept_keyword("TEMPTABLE") {
            return self.parse_create_temp_table();
        }
        // `CREATE DYNAMODB TABLE` is the same statement as `CREATE TABLE`.
        let _dynamodb = self.accept_keyword("DYNAMODB");
        self.expect_keyword("TABLE")?;
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.expect_ident()?;
        self.expect_symbol('(')?;
        let mut attributes = Vec::new();
        let mut throughput = None;
        loop {
            if self.accept_keyword("THROUGHPUT") || self.accept_keyword("TP") {
                throughput = Some(self.parse_throughput_after_keyword()?);
            } else {
                attributes.push(self.parse_attribute()?);
            }
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol(')')?;
            break;
        }
        let global_indexes = self.parse_global_indexes()?;
        Ok(Statement::CreateTable {
            if_not_exists,
            name,
            attributes,
            throughput,
            global_indexes,
        })
    }

    fn parse_create_local_table(&mut self) -> Result<Statement, ParseError> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.expect_ident()?;
        self.expect_keyword("AS")?;
        let path = self.expect_string()?;
        Ok(Statement::CreateLocalTable {
            if_not_exists,
            name,
            path,
        })
    }

    fn parse_create_temp_table(&mut self) -> Result<Statement, ParseError> {
        let if_not_exists = self.parse_if_not_exists()?;
        let name = self.expect_ident()?;
        self.expect_keyword("AS")?;
        self.expect_symbol('(')?;
        let query_start = self.pos;
        let query = self.parse_with_query()?;
        let query_text = self.token_slice(query_start, self.pos);
        self.expect_symbol(')')?;
        Ok(Statement::CreateTempTable {
            if_not_exists,
            name,
            query_text,
            query: Box::new(query),
        })
    }

    fn parse_with(&mut self) -> Result<Statement, ParseError> {
        let mut ctes = Vec::new();
        loop {
            let name = self.expect_ident()?;
            self.expect_keyword("AS")?;
            self.expect_symbol('(')?;
            let query_start = self.pos;
            let query = self.parse_with_query()?;
            let query_text = self.token_slice(query_start, self.pos);
            self.expect_symbol(')')?;
            ctes.push(Cte {
                name,
                query_text,
                query: Box::new(query),
            });
            if !self.accept_symbol(',') {
                break;
            }
        }
        let body = self.parse_with_query()?;
        Ok(Statement::With {
            ctes,
            body: Box::new(body),
        })
    }

    fn parse_with_query(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("SELECT") {
            self.parse_select()
        } else if self.accept_keyword("SCAN") {
            self.parse_scan()
        } else if self.accept_keyword("WITH") {
            self.parse_with()
        } else {
            Err(self.error("expected SELECT or SCAN"))
        }
    }

    fn parse_if_not_exists(&mut self) -> Result<bool, ParseError> {
        if self.accept_keyword("IF") {
            self.expect_keyword("NOT")?;
            self.expect_keyword("EXISTS")?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn parse_if_exists(&mut self) -> Result<bool, ParseError> {
        if self.accept_keyword("IF") {
            self.expect_keyword("EXISTS")?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Source text covering tokens `[start, end)`.
    fn token_slice(&self, start: usize, end: usize) -> String {
        let from = self.offsets.get(start).copied().unwrap_or(0);
        let to = self.offsets.get(end).copied().unwrap_or(self.input.len());
        self.input.get(from..to).unwrap_or("").trim().to_string()
    }

    fn parse_attribute(&mut self) -> Result<Attribute, ParseError> {
        let name = self.expect_ident()?;
        let attr_type = self.parse_attribute_type()?;
        let mut local_index = None;
        let key_type = if self.accept_keyword("HASH") {
            self.expect_keyword("KEY")?;
            Some(KeyType::Hash)
        } else if self.accept_keyword("RANGE") {
            self.expect_keyword("KEY")?;
            Some(KeyType::Range)
        } else {
            local_index = self.parse_local_index()?;
            None
        };
        Ok(Attribute {
            name,
            attr_type,
            key_type,
            local_index,
        })
    }

    fn parse_attribute_type(&mut self) -> Result<AttributeType, ParseError> {
        let ident = self.expect_ident()?;
        Ok(match ident.to_ascii_uppercase().as_str() {
            "STRING" => AttributeType::String,
            "NUMBER" => AttributeType::Number,
            "BINARY" => AttributeType::Binary,
            "BOOL" | "BOOLEAN" => AttributeType::Bool,
            _ => AttributeType::Other(ident),
        })
    }

    fn parse_local_index(&mut self) -> Result<Option<LocalIndex>, ParseError> {
        let projection = if self.accept_keyword("KEYS") {
            self.expect_keyword("INDEX")?;
            ProjectionKind::Keys
        } else if self.accept_keyword("INCLUDE") {
            self.expect_keyword("INDEX")?;
            ProjectionKind::Include
        } else if self.accept_keyword("INDEX") {
            ProjectionKind::All
        } else {
            return Ok(None);
        };
        self.expect_symbol('(')?;
        let name = self.expect_string_or_ident()?;
        let includes = if self.accept_symbol(',') {
            self.parse_string_list()?
        } else {
            Vec::new()
        };
        self.expect_symbol(')')?;
        Ok(Some(LocalIndex {
            name,
            projection,
            includes,
        }))
    }

    fn parse_global_indexes(&mut self) -> Result<Vec<GlobalIndex>, ParseError> {
        let mut indexes = Vec::new();
        while self.accept_keyword("GLOBAL") {
            let projection = if self.accept_keyword("KEYS") {
                ProjectionKind::Keys
            } else if self.accept_keyword("INCLUDE") {
                ProjectionKind::Include
            } else {
                let _ = self.accept_keyword("ALL");
                ProjectionKind::All
            };
            self.expect_keyword("INDEX")?;
            indexes.push(self.parse_global_index_body(projection)?);
        }
        Ok(indexes)
    }

    fn parse_global_index_body(
        &mut self,
        projection: ProjectionKind,
    ) -> Result<GlobalIndex, ParseError> {
        self.expect_symbol('(')?;
        let name = self.expect_string_or_ident()?;
        self.expect_symbol(',')?;
        let hash_key = self.expect_ident()?;
        let hash_key_type = self.parse_optional_attribute_type();
        let mut range_key = None;
        let mut range_key_type = None;
        let mut includes = Vec::new();
        let mut throughput = None;
        while self.accept_symbol(',') {
            if self.accept_keyword("THROUGHPUT") || self.accept_keyword("TP") {
                throughput = Some(self.parse_throughput_after_keyword()?);
            } else if self.peek_symbol('[') {
                includes = self.parse_string_list()?;
            } else {
                let part = self.expect_ident()?;
                let key_type = self.parse_optional_attribute_type();
                if range_key.replace(part).is_some() {
                    return Err(self.error("too many global index key fields"));
                }
                range_key_type = key_type;
            }
        }
        self.expect_symbol(')')?;
        Ok(GlobalIndex {
            name,
            projection,
            hash_key,
            hash_key_type,
            range_key,
            range_key_type,
            includes,
            throughput,
        })
    }

    fn parse_throughput_after_keyword(&mut self) -> Result<Throughput, ParseError> {
        self.expect_symbol('(')?;
        let read = self.parse_value_or_star()?;
        self.expect_symbol(',')?;
        let write = self.parse_value_or_star()?;
        self.expect_symbol(')')?;
        Ok(Throughput { read, write })
    }

    fn parse_drop(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("LOCALTABLE") {
            let if_exists = self.parse_if_exists()?;
            let name = self.expect_ident()?;
            return Ok(Statement::DropLocalTable { if_exists, name });
        }
        if self.accept_keyword("TEMPTABLE") {
            let if_exists = self.parse_if_exists()?;
            let name = self.expect_ident()?;
            return Ok(Statement::DropTempTable { if_exists, name });
        }
        // `DROP DYNAMODB TABLE` is the same statement as `DROP TABLE`.
        let _dynamodb = self.accept_keyword("DYNAMODB");
        self.expect_keyword("TABLE")?;
        let if_exists = self.parse_if_exists()?;
        let name = self.expect_ident()?;
        Ok(Statement::DropTable { if_exists, name })
    }

    fn parse_insert(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword("INTO")?;
        let table = self.expect_ident()?;
        let form = if self.peek_keyword_form() {
            InsertForm::Keyword {
                rows: self.parse_keyword_insert_rows()?,
            }
        } else {
            self.expect_symbol('(')?;
            let columns = self.parse_ident_list(')')?;
            self.expect_keyword("VALUES")?;
            let mut rows = Vec::new();
            loop {
                self.expect_symbol('(')?;
                let mut row = Vec::new();
                if !self.accept_symbol(')') {
                    loop {
                        row.push(self.parse_value()?);
                        if self.accept_symbol(',') {
                            continue;
                        }
                        self.expect_symbol(')')?;
                        break;
                    }
                }
                rows.push(row);
                if !self.accept_symbol(',') {
                    break;
                }
            }
            InsertForm::Values { columns, rows }
        };
        let throttle = if self.accept_keyword("THROTTLE") {
            Some(self.parse_throttle_clause()?)
        } else {
            None
        };
        Ok(Statement::Insert {
            table,
            form,
            throttle,
        })
    }

    fn peek_keyword_form(&self) -> bool {
        if !self.peek_symbol('(') {
            return false;
        }
        // Keyword INSERT keys are `ident (- ident)* = value`.
        let mut index = self.pos + 1;
        match self.tokens.get(index) {
            Some(Token::Ident(_)) => index += 1,
            _ => return false,
        }
        while matches!(self.tokens.get(index), Some(Token::Symbol('-')))
            && matches!(self.tokens.get(index + 1), Some(Token::Ident(_)))
        {
            index += 2;
        }
        matches!(self.tokens.get(index), Some(Token::Symbol('=')))
    }

    fn parse_keyword_insert_rows(&mut self) -> Result<Vec<Vec<(String, Value)>>, ParseError> {
        let mut rows = Vec::new();
        loop {
            self.expect_symbol('(')?;
            let mut pairs = Vec::new();
            loop {
                let key = self.parse_hyphenated_ident()?;
                self.expect_symbol('=')?;
                let value = self.parse_value()?;
                pairs.push((key, value));
                if self.accept_symbol(',') {
                    continue;
                }
                self.expect_symbol(')')?;
                break;
            }
            rows.push(pairs);
            if !self.accept_symbol(',') {
                break;
            }
        }
        Ok(rows)
    }

    fn parse_delete(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword("FROM")?;
        let table = self.expect_ident()?;
        let (condition, options) = self.parse_mutation_tail()?;
        Ok(Statement::Delete {
            table,
            condition,
            options,
        })
    }

    fn parse_update(&mut self) -> Result<Statement, ParseError> {
        let table = self.expect_ident()?;
        let update = self.parse_update_expr_until(|parser| {
            parser.peek_keyword("WHERE")
                || parser.peek_keyword("KEYS")
                || parser.peek_keyword("USING")
                || parser.peek_keyword("RETURNS")
                || parser.peek_keyword("THROTTLE")
                || parser.peek_symbol(';')
                || parser.is_eof()
        })?;
        let mut options = QueryOptions::default();
        let condition = self.parse_query_condition(&mut options)?;
        if self.accept_keyword("USING") {
            options.using_index = Some(self.parse_index_name()?);
        }
        let returns = if self.accept_keyword("RETURNS") {
            Some(self.collect_until(|parser| {
                parser.peek_keyword("THROTTLE") || parser.peek_symbol(';') || parser.is_eof()
            }))
        } else {
            None
        };
        if self.accept_keyword("THROTTLE") {
            options.throttle = Some(self.parse_throttle_clause()?);
        }
        if !self.is_eof() && !self.peek_symbol(';') {
            return Err(self.error("unexpected token after UPDATE"));
        }
        Ok(Statement::Update {
            table,
            update,
            condition,
            returns,
            options,
        })
    }

    fn parse_scan(&mut self) -> Result<Statement, ParseError> {
        let mut options = QueryOptions::default();
        if self.accept_keyword("CONSISTENT") {
            options.consistent = true;
        }
        let selection = self.parse_selection_until(|parser| parser.peek_keyword("FROM"))?;
        self.expect_keyword("FROM")?;
        let table = self.expect_ident()?;
        let joins = self.parse_joins(&table)?;
        let (condition, tail_options) = self.parse_query_tail()?;
        options = merge_query_options(options, tail_options);
        reject_count_with_save(&selection, &options)?;
        Ok(Statement::Scan {
            table,
            selection,
            condition,
            options,
            joins,
        })
    }

    fn parse_select(&mut self) -> Result<Statement, ParseError> {
        let mut options = QueryOptions::default();
        if self.accept_keyword("CONSISTENT") {
            options.consistent = true;
        }
        let selection = self.parse_selection_until(|parser| parser.peek_keyword("FROM"))?;
        self.expect_keyword("FROM")?;
        let table = self.expect_ident()?;
        let joins = self.parse_joins(&table)?;
        let (condition, tail_options) = self.parse_query_tail()?;
        options = merge_query_options(options, tail_options);
        reject_count_with_save(&selection, &options)?;
        Ok(Statement::Select {
            table,
            selection,
            condition,
            options,
            joins,
        })
    }

    /// Zero or more `JOIN other ON left.column = right.column` clauses.
    fn parse_joins(&mut self, from_table: &str) -> Result<Vec<EquiJoin>, ParseError> {
        let mut known = vec![from_table.to_string()];
        let mut joins = Vec::new();
        while self.accept_keyword("JOIN") {
            let right_table = self.expect_ident()?;
            if known
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&right_table))
            {
                return Err(self.error("JOIN needs a different table"));
            }
            self.expect_keyword("ON")?;
            let (q1, a1) = self.parse_join_ref()?;
            self.expect_symbol('=')?;
            let (q2, a2) = self.parse_join_ref()?;
            let (left_table, left_attr, right_attr) =
                assign_join_attrs(&known, &right_table, q1, a1, q2, a2).ok_or_else(|| {
                    self.error(format!(
                        "ON must compare one new table column with {}.column",
                        known.join(" or ")
                    ))
                })?;
            joins.push(EquiJoin {
                table: right_table.clone(),
                left_attr,
                right_attr,
                left_table,
            });
            known.push(right_table);
        }
        Ok(joins)
    }

    fn parse_join_ref(&mut self) -> Result<(Option<String>, String), ParseError> {
        // `table.column` is one identifier. `.` is part of the name, as in WHERE paths.
        let name = self.expect_ident()?;
        match name.split_once('.') {
            Some((qualifier, attr))
                if !qualifier.is_empty() && !attr.is_empty() && !attr.contains('.') =>
            {
                Ok((Some(qualifier.to_string()), attr.to_string()))
            }
            Some(_) => Err(self.error("ON column is table.column")),
            None => Ok((None, name)),
        }
    }

    fn parse_query_tail(&mut self) -> Result<(Option<Condition>, QueryOptions), ParseError> {
        let mut options = QueryOptions::default();
        let condition = self.parse_query_condition(&mut options)?;
        self.parse_query_options(&mut options)?;
        Ok((condition, options))
    }

    fn parse_mutation_tail(&mut self) -> Result<(Option<Condition>, QueryOptions), ParseError> {
        let mut options = QueryOptions::default();
        let condition = self.parse_query_condition(&mut options)?;
        while !self.is_eof() && !self.peek_symbol(';') {
            if self.accept_keyword("USING") {
                options.using_index = Some(self.parse_index_name()?);
            } else if self.accept_keyword("THROTTLE") {
                options.throttle = Some(self.parse_throttle_clause()?);
            } else {
                return Err(self.error("unexpected token in DELETE/UPDATE"));
            }
        }
        Ok((condition, options))
    }

    fn parse_query_condition(
        &mut self,
        options: &mut QueryOptions,
    ) -> Result<Option<Condition>, ParseError> {
        if self.accept_keyword("KEYS") {
            self.expect_keyword("IN")?;
            options.keys_in = Some(self.parse_keys_in_list()?);
        }
        // Match pyparsing Optional(WHERE + condition): on failure, backtrack so
        // the statement-level parser reports the error at WHERE.
        if self.peek_keyword("WHERE") {
            let saved = self.pos;
            self.pos += 1;
            match self.parse_condition() {
                Ok(condition) => Ok(Some(condition)),
                // A key list in the wrong shape says exactly what is wrong; keep that message.
                Err(err) if err.message.starts_with(KEY_FORMAT) => Err(err),
                Err(_) => {
                    self.pos = saved;
                    Ok(None)
                }
            }
        } else {
            Ok(None)
        }
    }

    fn parse_query_options(&mut self, options: &mut QueryOptions) -> Result<(), ParseError> {
        // `)` ends `CREATE TEMPTABLE name AS (SELECT ...)`.
        while !self.is_eof() && !self.peek_symbol(';') && !self.peek_symbol(')') {
            if self.accept_keyword("USING") {
                options.using_index = Some(self.parse_index_name()?);
            } else if self.accept_keyword("LIMIT") {
                options.limit = Some(self.expect_usize()?);
            } else if self.accept_keyword("SCAN") {
                self.expect_keyword("LIMIT")?;
                options.scan_limit = Some(self.expect_usize()?);
            } else if self.accept_keyword("ORDER") {
                self.expect_keyword("BY")?;
                let field = self.expect_ident()?;
                // Optional ASC/DESC after ORDER BY mirrors Python's separate `ordering` clause.
                let descending = if self.accept_keyword("DESC") {
                    options.descending = Some(true);
                    true
                } else if self.accept_keyword("ASC") {
                    options.descending = Some(false);
                    false
                } else {
                    false
                };
                options.order_by = Some(OrderBy { field, descending });
            } else if self.accept_keyword("DESC") {
                options.descending = Some(true);
            } else if self.accept_keyword("ASC") {
                options.descending = Some(false);
            } else if self.accept_keyword("THROTTLE") {
                options.throttle = Some(self.parse_throttle_clause()?);
            } else if self.accept_keyword("SAVE") {
                options.save_file = Some(self.parse_filename()?);
                if self.accept_keyword("CREATE") {
                    self.expect_keyword("PARENTS")?;
                    options.save_create_parents = true;
                }
            } else if self.peek_keyword("CREATE") {
                return Err(self.error(if options.save_file.is_none() {
                    "CREATE PARENTS requires SAVE"
                } else {
                    "CREATE PARENTS follows the SAVE filename"
                }));
            } else {
                return Err(self.error("unexpected token in query options"));
            }
        }
        Ok(())
    }

    /// Python `filename = quotedString | Regex(r"[0-9A-Za-z/_\-\.]+")`.
    fn parse_filename(&mut self) -> Result<String, ParseError> {
        if let Some(Token::String(value)) = self.peek().cloned() {
            self.pos += 1;
            return Ok(value);
        }
        let mut path = String::new();
        loop {
            match self.peek().cloned() {
                Some(Token::Ident(value)) | Some(Token::Number(value)) => {
                    // `SAVE path CREATE PARENTS` keeps the clause out of an unquoted path.
                    if value.eq_ignore_ascii_case("CREATE")
                        && matches!(
                            self.tokens.get(self.pos + 1),
                            Some(Token::Ident(next)) if next.eq_ignore_ascii_case("PARENTS")
                        )
                    {
                        break;
                    }
                    self.pos += 1;
                    path.push_str(&value);
                }
                Some(Token::Symbol('/')) => {
                    self.pos += 1;
                    path.push('/');
                }
                Some(Token::Symbol('-')) if !path.is_empty() => {
                    self.pos += 1;
                    path.push('-');
                }
                Some(Token::Symbol('.')) if !path.is_empty() => {
                    self.pos += 1;
                    path.push('.');
                }
                _ => break,
            }
        }
        if path.is_empty() {
            Err(self.error("expected filename after SAVE"))
        } else {
            Ok(path)
        }
    }

    fn parse_keys_in_list(&mut self) -> Result<Vec<Vec<Value>>, ParseError> {
        let mut keys = Vec::new();
        loop {
            if !keys.is_empty() && self.keys_in_list_ends() {
                break;
            }
            if self.accept_symbol('(') {
                keys.extend(self.parse_keys_in_group()?);
            } else {
                keys.push(vec![self.parse_keys_in_value()?]);
            }
            if !self.accept_symbol(',') {
                break;
            }
        }
        if keys.is_empty() {
            Err(self.error("expected keys after KEYS IN"))
        } else {
            Ok(keys)
        }
    }

    fn parse_keys_in_group(&mut self) -> Result<Vec<Vec<Value>>, ParseError> {
        let mut elems = Vec::new();
        loop {
            if self.peek_symbol(')') {
                break;
            }
            if self.accept_symbol('(') {
                elems.push(KeysInElem::Keys(self.parse_keys_in_group()?));
            } else {
                elems.push(KeysInElem::Value(self.parse_keys_in_value()?));
            }
            if self.accept_symbol(',') {
                continue;
            }
            break;
        }
        self.expect_symbol(')')?;
        let values = elems
            .iter()
            .filter(|elem| matches!(elem, KeysInElem::Value(_)))
            .count();
        if values == elems.len() && values > 2 {
            return Err(self.error(KEY_PARTS_ERROR));
        }
        Ok(collapse_keys_in_group(elems))
    }

    fn parse_keys_in_value(&mut self) -> Result<Value, ParseError> {
        match self.peek() {
            Some(Token::Ident(value))
                if !is_value_keyword(value)
                    && !is_timestamp_keyword(value)
                    && !value.eq_ignore_ascii_case("MS")
                    && !value.eq_ignore_ascii_case("INTERVAL") =>
            {
                let value = value.clone();
                self.pos += 1;
                Ok(Value::String(value))
            }
            Some(Token::Symbol('(')) => Err(self.error("expected key value")),
            _ => self.parse_value(),
        }
    }

    fn keys_in_list_ends(&self) -> bool {
        self.is_eof()
            || self.peek_symbol(';')
            || self.peek_symbol(')')
            || matches!(
                self.peek(),
                Some(Token::Ident(value)) if is_keys_in_list_end_keyword(value)
            )
    }

    fn parse_index_name(&mut self) -> Result<String, ParseError> {
        if self.accept_symbol('-') {
            Ok("-".to_string())
        } else {
            self.expect_ident()
        }
    }

    fn parse_throttle_clause(&mut self) -> Result<ThrottleConfig, ParseError> {
        Ok(ThrottleConfig {
            read_per_second: self.parse_throttle_rate()?,
            write_per_second: self.parse_throttle_rate()?,
        })
    }

    fn parse_throttle_rate(&mut self) -> Result<f64, ParseError> {
        if self.accept_symbol('*') {
            return Ok(f64::MAX);
        }
        let value = if let Some(Token::Number(value)) = self.tokens.get(self.pos).cloned() {
            self.pos += 1;
            value
        } else {
            self.expect_usize()?.to_string()
        };
        if self.accept_symbol('%') {
            return Ok(value
                .parse::<f64>()
                .map_err(|_| self.error("invalid throttle rate"))?
                / 100.0);
        }
        value
            .parse::<f64>()
            .map_err(|_| self.error("invalid throttle rate"))
    }

    fn parse_alter(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword("TABLE")?;
        let table = self.expect_ident()?;
        let action = if self.accept_keyword("SET") {
            let index = if self.accept_keyword("INDEX") {
                Some(self.expect_ident()?)
            } else {
                None
            };
            self.expect_keyword("THROUGHPUT")
                .or_else(|_| self.expect_keyword("TP"))?;
            AlterAction::SetThroughput {
                index,
                throughput: self.parse_throughput_after_keyword()?,
            }
        } else if self.accept_keyword("DROP") {
            self.expect_keyword("INDEX")?;
            let name = self.expect_ident()?;
            let if_exists = if self.accept_keyword("IF") {
                self.expect_keyword("EXISTS")?;
                true
            } else {
                false
            };
            AlterAction::DropIndex { name, if_exists }
        } else if self.accept_keyword("CREATE") {
            self.expect_keyword("GLOBAL")?;
            let projection = if self.accept_keyword("KEYS") {
                ProjectionKind::Keys
            } else if self.accept_keyword("INCLUDE") {
                ProjectionKind::Include
            } else {
                ProjectionKind::All
            };
            self.expect_keyword("INDEX")?;
            let index = self.parse_global_index_body(projection)?;
            let if_not_exists = if self.accept_keyword("IF") {
                self.expect_keyword("NOT")?;
                self.expect_keyword("EXISTS")?;
                true
            } else {
                false
            };
            AlterAction::CreateGlobalIndex {
                index,
                if_not_exists,
            }
        } else {
            return Err(self.error("expected ALTER action"));
        };
        Ok(Statement::AlterTable { table, action })
    }

    fn parse_dump(&mut self) -> Result<Statement, ParseError> {
        self.expect_keyword("SCHEMA")?;
        let mut tables = Vec::new();
        while !self.is_eof() && !self.peek_symbol(';') {
            tables.push(self.expect_ident()?);
            if !self.accept_symbol(',') {
                break;
            }
        }
        Ok(Statement::DumpSchema {
            tables: if tables.is_empty() {
                None
            } else {
                Some(tables)
            },
        })
    }

    fn parse_describe(&mut self) -> Result<Statement, ParseError> {
        let table = self.expect_ident()?;
        Ok(Statement::Describe { table })
    }

    fn parse_help(&mut self) -> Result<Statement, ParseError> {
        let topic = if self.is_eof() || self.peek_symbol(';') {
            None
        } else {
            Some(self.expect_ident()?)
        };
        Ok(Statement::Help { topic })
    }

    fn parse_show(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("MCP") {
            if !self.accept_keyword("GRANTS") {
                return Err(self.error("expected SHOW MCP GRANTS"));
            }
            return Ok(Statement::ShowMcpGrants);
        }
        self.expect_keyword("TABLES")?;
        self.parse_show_tables_like()
    }

    fn parse_grant(&mut self) -> Result<Statement, ParseError> {
        self.expect_mcp_read_temptable("GRANT MCP READ ON TEMPTABLE name")?;
        Ok(Statement::Grant {
            tables: self.parse_table_name_list()?,
        })
    }

    fn parse_revoke(&mut self) -> Result<Statement, ParseError> {
        if !self.accept_keyword("MCP") || !self.accept_keyword("READ") {
            return Err(
                self.error("expected REVOKE MCP READ ON TEMPTABLE name or REVOKE MCP READ ALL")
            );
        }
        if self.accept_keyword("ALL") {
            return Ok(Statement::Revoke { tables: None });
        }
        if !self.accept_keyword("ON") || !self.accept_keyword("TEMPTABLE") {
            return Err(
                self.error("expected REVOKE MCP READ ON TEMPTABLE name or REVOKE MCP READ ALL")
            );
        }
        Ok(Statement::Revoke {
            tables: Some(self.parse_table_name_list()?),
        })
    }

    fn expect_mcp_read_temptable(&mut self, syntax: &str) -> Result<(), ParseError> {
        if self.accept_keyword("MCP")
            && self.accept_keyword("READ")
            && self.accept_keyword("ON")
            && self.accept_keyword("TEMPTABLE")
        {
            return Ok(());
        }
        Err(self.error(format!("expected {syntax}")))
    }

    fn parse_table_name_list(&mut self) -> Result<Vec<String>, ParseError> {
        let mut names = vec![self.expect_ident()?];
        while self.accept_symbol(',') {
            names.push(self.expect_ident()?);
        }
        Ok(names)
    }

    /// The rest of `SHOW TABLES` (or `ST`): an optional `LIKE 'pattern'`.
    fn parse_show_tables_like(&mut self) -> Result<Statement, ParseError> {
        let like = if self.accept_keyword("LIKE") {
            Some(self.expect_string()?)
        } else {
            None
        };
        Ok(Statement::ShowTables { like })
    }

    /// `ST` is short for `SHOW TABLES`. `ST LIKE 'p'` and `ST 'p'` use the pattern as written;
    /// a bare name, `ST posts`, lists the tables whose names contain it (`LIKE '%posts%'`).
    fn parse_st(&mut self) -> Result<Statement, ParseError> {
        if self.accept_keyword("LIKE") {
            let like = self.expect_string()?;
            return Ok(Statement::ShowTables { like: Some(like) });
        }
        let like = match self.peek().cloned() {
            Some(Token::String(pattern)) => {
                self.pos += 1;
                Some(pattern)
            }
            Some(Token::Ident(name)) => {
                self.pos += 1;
                Some(format!("%{name}%"))
            }
            _ => None,
        };
        Ok(Statement::ShowTables { like })
    }

    fn parse_ls(&mut self) -> Result<Statement, ParseError> {
        let mut pattern = None;
        let mut refresh = false;
        let mut background = false;
        let mut metrics = false;
        while !self.is_eof() && !self.peek_symbol(';') {
            if self.peek_ls_option() {
                let name = self.expect_ident()?.to_ascii_lowercase();
                self.expect_symbol('=')?;
                let value = self.parse_ls_bool()?;
                match name.as_str() {
                    "refresh" => refresh = value,
                    "async" => background = value,
                    "metrics" => metrics = value,
                    other => {
                        return Err(self.error(format!("unknown ls option '{other}'")));
                    }
                }
            } else if pattern.is_none() {
                pattern = Some(self.parse_ls_pattern()?);
            } else {
                return Err(self.error("unexpected extra ls argument"));
            }
        }
        Ok(Statement::Ls {
            pattern,
            refresh,
            background,
            metrics,
        })
    }

    fn peek_ls_option(&self) -> bool {
        matches!(self.peek(), Some(Token::Ident(_)))
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Symbol('=')))
    }

    fn parse_ls_bool(&mut self) -> Result<bool, ParseError> {
        let text = match self.next().cloned() {
            Some(Token::Ident(value) | Token::Number(value) | Token::String(value)) => value,
            Some(token) => {
                return Err(self.error_at_previous(format!("expected true or false, got {token:?}")))
            }
            None => return Err(self.error("expected true or false")),
        };
        Ok(matches!(
            text.to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ))
    }

    /// A filename glob: adjacent idents, `*`, `?`, and `-`, or one quoted string.
    fn parse_ls_pattern(&mut self) -> Result<String, ParseError> {
        if matches!(self.peek(), Some(Token::String(_))) {
            return self.expect_string();
        }
        if !self.peek_ls_glob_atom() {
            return Err(self.error("expected a table pattern"));
        }
        let mut pattern = String::new();
        let mut previous = None;
        while self.peek_ls_glob_atom() {
            if let Some(previous) = previous {
                if !self.tokens_touch(previous, self.pos) {
                    break;
                }
            }
            let index = self.pos;
            pattern.push_str(&self.take_ls_glob_atom()?);
            previous = Some(index);
        }
        Ok(pattern)
    }

    fn peek_ls_glob_atom(&self) -> bool {
        matches!(
            self.peek(),
            Some(Token::Ident(_) | Token::Star) | Some(Token::Symbol('-' | '?'))
        )
    }

    fn take_ls_glob_atom(&mut self) -> Result<String, ParseError> {
        match self.next().cloned() {
            Some(Token::Ident(value)) => Ok(value),
            Some(Token::Star) => Ok("*".to_string()),
            Some(Token::Symbol('-')) => Ok("-".to_string()),
            Some(Token::Symbol('?')) => Ok("?".to_string()),
            Some(token) => {
                Err(self.error_at_previous(format!("expected a table pattern, got {token:?}")))
            }
            None => Err(self.error("expected a table pattern")),
        }
    }

    fn tokens_touch(&self, left: usize, right: usize) -> bool {
        let Some(token) = self.tokens.get(left) else {
            return false;
        };
        let Some(&right_at) = self.offsets.get(right) else {
            return false;
        };
        self.offsets.get(left).copied().unwrap_or(0) + token_width(token) == right_at
    }

    fn parse_load(&mut self) -> Result<Statement, ParseError> {
        let file = self.expect_string_or_ident()?;
        self.expect_keyword("INTO")?;
        let table = self.expect_ident()?;
        self.skip_statement_tail();
        Ok(Statement::Load { file, table })
    }

    fn parse_selection_until<F>(&mut self, stop: F) -> Result<Selection, ParseError>
    where
        F: Fn(&Self) -> bool,
    {
        let raw = self.collect_until(stop);
        let raw = raw.trim();
        if raw.is_empty() || raw == "*" {
            return Ok(Selection::All);
        }
        if raw.eq_ignore_ascii_case("count ( * )") || raw.eq_ignore_ascii_case("count(*)") {
            return Ok(Selection::CountAll);
        }
        let items = raw
            .split(',')
            .map(|item| {
                let item = item.trim();
                let upper = item.to_ascii_uppercase();
                if let Some(index) = upper.rfind(" AS ") {
                    SelectionItem {
                        expression: compact_path_punctuation(&item[..index]),
                        alias: Some(item[index + 4..].trim().to_string()),
                    }
                } else {
                    SelectionItem {
                        expression: compact_path_punctuation(item),
                        alias: None,
                    }
                }
            })
            .collect();
        Ok(Selection::Items(items))
    }

    fn parse_update_expr_until<F>(&mut self, stop: F) -> Result<UpdateExpr, ParseError>
    where
        F: Fn(&Self) -> bool,
    {
        let raw = self.collect_until(stop);
        parse_update_expr_raw(&raw)
    }

    fn parse_condition(&mut self) -> Result<Condition, ParseError> {
        self.parse_or_condition()
    }

    fn parse_or_condition(&mut self) -> Result<Condition, ParseError> {
        let mut conditions = vec![self.parse_and_condition()?];
        while self.accept_keyword("OR") {
            conditions.push(self.parse_and_condition()?);
        }
        if conditions.len() == 1 {
            Ok(conditions.remove(0))
        } else {
            Ok(Condition::Or(conditions))
        }
    }

    fn parse_and_condition(&mut self) -> Result<Condition, ParseError> {
        let mut conditions = vec![self.parse_primary_condition()?];
        while self.accept_keyword("AND") {
            conditions.push(self.parse_primary_condition()?);
        }
        if conditions.len() == 1 {
            Ok(conditions.remove(0))
        } else {
            Ok(Condition::And(conditions))
        }
    }

    fn parse_primary_condition(&mut self) -> Result<Condition, ParseError> {
        // `not = 1` compares an attribute named `not`; `NOT a = 1` negates.
        if self.peek_keyword("NOT") && !self.comparison_after_word() && self.accept_keyword("NOT") {
            return Ok(Condition::Not(Box::new(self.parse_primary_condition()?)));
        }
        if self.peek_tuple_in() {
            return self.parse_tuple_in();
        }
        if self.accept_symbol('(') {
            let condition = self.parse_condition()?;
            self.expect_symbol(')')?;
            return Ok(condition);
        }
        self.parse_comparison()
    }

    /// `(a, b) IN`: a parenthesized list of plain field names followed by IN.
    fn peek_tuple_in(&self) -> bool {
        if !matches!(self.tokens.get(self.pos), Some(Token::Symbol('('))) {
            return false;
        }
        let mut at = self.pos + 1;
        let mut fields = 0;
        loop {
            match self.tokens.get(at) {
                Some(Token::Ident(_)) => fields += 1,
                _ => return false,
            }
            at += 1;
            match self.tokens.get(at) {
                Some(Token::Symbol(',')) => at += 1,
                Some(Token::Symbol(')')) => break,
                _ => return false,
            }
        }
        fields >= 2
            && matches!(self.tokens.get(at + 1), Some(Token::Ident(word)) if word.eq_ignore_ascii_case("IN"))
    }

    fn parse_tuple_in(&mut self) -> Result<Condition, ParseError> {
        self.expect_symbol('(')?;
        let mut fields = vec![self.parse_field_path()?];
        while self.accept_symbol(',') {
            fields.push(self.parse_field_path()?);
        }
        self.expect_symbol(')')?;
        if fields.len() > 2 {
            return Err(self.error(KEY_PARTS_ERROR));
        }
        self.expect_keyword("IN")?;
        self.expect_symbol('(')?;
        let mut tuples = Vec::new();
        loop {
            if !self.accept_symbol('(') {
                return Err(self.error(format!(
                    "key list: ({}) IN takes tuples: (({}))",
                    fields.join(", "),
                    vec!["…"; fields.len()].join(", ")
                )));
            }
            let mut tuple = vec![self.parse_keys_in_value()?];
            while self.accept_symbol(',') {
                tuple.push(self.parse_keys_in_value()?);
            }
            self.expect_symbol(')')?;
            if tuple.len() != fields.len() {
                return Err(self.error(format!(
                    "key list: each tuple needs {} values, one per field in ({})",
                    fields.len(),
                    fields.join(", ")
                )));
            }
            tuples.push(tuple);
            if self.accept_symbol(',') {
                continue;
            }
            break;
        }
        self.expect_symbol(')')?;
        Ok(Condition::InTuples { fields, tuples })
    }

    fn parse_comparison(&mut self) -> Result<Condition, ParseError> {
        // `size(tags) > 2` is the function; `size = 1` compares an attribute named `size`.
        if self.peek_keyword("SIZE") && self.symbol_after_word('(') && self.accept_keyword("SIZE") {
            self.expect_symbol('(')?;
            let field = self.parse_field_path()?;
            self.expect_symbol(')')?;
            let op = self.parse_compare_op()?;
            let value = self.parse_value()?;
            return Ok(Condition::Size { field, op, value });
        }
        if self.peek_function_condition() {
            return self.parse_function_condition();
        }
        let field = self.parse_field_path()?;
        if self.accept_keyword("BETWEEN") {
            let low = self.parse_value()?;
            self.expect_keyword("AND")?;
            let high = self.parse_value()?;
            return Ok(Condition::Between { field, low, high });
        }
        if self.accept_keyword("IN") {
            self.expect_symbol('(')?;
            let mut values = Vec::new();
            if !self.accept_symbol(')') {
                loop {
                    if self.peek_symbol('(') {
                        return Err(self.error(format!(
                            "key list: {field} IN takes single values. Pairs go in (hash, range) IN ((…), (…))"
                        )));
                    }
                    values.push(self.parse_keys_in_value()?);
                    if self.accept_symbol(',') {
                        continue;
                    }
                    self.expect_symbol(')')?;
                    break;
                }
            }
            return Ok(Condition::In { field, values });
        }
        let op = self.parse_compare_op()?;
        let rhs = self.parse_condition_operand()?;
        Ok(Condition::Compare { field, op, rhs })
    }

    fn parse_function_condition(&mut self) -> Result<Condition, ParseError> {
        let name = self.expect_ident()?.to_ascii_lowercase();
        self.expect_symbol('(')?;
        if name.eq_ignore_ascii_case("ATTRIBUTE_TYPE") {
            let field = self.parse_field_path()?;
            self.expect_symbol(',')?;
            let ty = self.expect_string_or_ident()?;
            self.expect_symbol(')')?;
            return Ok(Condition::AttributeType { field, ty });
        }
        let mut args = Vec::new();
        if !self.accept_symbol(')') {
            // First operand is a document path. Python accepts a quoted name
            // (`contains('foo', 'bar')`); treat that string as the field.
            args.push(self.parse_function_path_arg()?);
            while self.accept_symbol(',') {
                args.push(self.parse_condition_operand()?);
            }
            self.expect_symbol(')')?;
        }
        Ok(Condition::Function { name, args })
    }

    fn parse_function_path_arg(&mut self) -> Result<ConditionOperand, ParseError> {
        if let Some(Token::String(value)) = self.peek().cloned() {
            self.pos += 1;
            return Ok(ConditionOperand::Field(value));
        }
        self.parse_condition_operand()
    }

    fn parse_condition_operand(&mut self) -> Result<ConditionOperand, ParseError> {
        match self.peek().cloned() {
            Some(Token::Ident(value))
                if !is_value_keyword(&value)
                    && !is_timestamp_keyword(&value)
                    && !value.eq_ignore_ascii_case("MS")
                    && !value.eq_ignore_ascii_case("INTERVAL") =>
            {
                Ok(ConditionOperand::Field(self.parse_field_path()?))
            }
            _ => Ok(ConditionOperand::Value(self.parse_value()?)),
        }
    }

    fn parse_field_path(&mut self) -> Result<String, ParseError> {
        let mut field = self.parse_hyphenated_ident()?;
        loop {
            if self.accept_symbol('[') {
                let index = self.expect_string_or_ident()?;
                self.expect_symbol(']')?;
                field.push('[');
                field.push_str(&index);
                field.push(']');
            } else if self.accept_symbol('.') {
                field.push('.');
                field.push_str(&self.parse_hyphenated_ident()?);
            } else {
                break;
            }
        }
        Ok(field)
    }

    /// Attribute / path segment that may include hyphens (`my-field`, `a-b-c`).
    ///
    /// The lexer already folds `-` into idents when there is no whitespace
    /// (`is_ident_part`). This also joins `Ident '-' Ident` when those tokens
    /// appear separately, matching Python's `Word(..., "_-.")` behavior.
    fn parse_hyphenated_ident(&mut self) -> Result<String, ParseError> {
        let mut name = self.expect_ident()?;
        while self.peek_symbol('-')
            && matches!(self.tokens.get(self.pos + 1), Some(Token::Ident(_)))
        {
            self.pos += 1;
            name.push('-');
            name.push_str(&self.expect_ident()?);
        }
        Ok(name)
    }

    fn peek_function_condition(&self) -> bool {
        // A function only when a `(` follows: `contains = 'x'` names an attribute.
        self.symbol_after_word('(')
            && matches!(
                self.peek(),
                Some(Token::Ident(value))
                    if matches!(
                        value.to_ascii_uppercase().as_str(),
                        "BEGINS_WITH"
                            | "ATTRIBUTE_EXISTS"
                            | "ATTRIBUTE_NOT_EXISTS"
                            | "ATTRIBUTE_TYPE"
                            | "CONTAINS"
                    )
            )
    }

    fn parse_compare_op(&mut self) -> Result<CompareOp, ParseError> {
        if self.accept_symbol('=') {
            Ok(CompareOp::Eq)
        } else if self.accept_symbol('<') {
            if self.accept_symbol('=') {
                Ok(CompareOp::Le)
            } else if self.accept_symbol('>') {
                Ok(CompareOp::Ne)
            } else {
                Ok(CompareOp::Lt)
            }
        } else if self.accept_symbol('>') {
            if self.accept_symbol('=') {
                Ok(CompareOp::Ge)
            } else {
                Ok(CompareOp::Gt)
            }
        } else if self.accept_symbol('!') {
            self.expect_symbol('=')?;
            Ok(CompareOp::Ne)
        } else {
            Err(self.error("expected comparison operator"))
        }
    }

    fn parse_value_or_star(&mut self) -> Result<Value, ParseError> {
        if self.accept_star() {
            Ok(Value::String("*".to_string()))
        } else {
            self.parse_value()
        }
    }

    fn parse_value(&mut self) -> Result<Value, ParseError> {
        match self.next().cloned() {
            Some(Token::String(value)) => Ok(Value::String(value)),
            Some(Token::Binary(value)) => Ok(Value::Binary(value)),
            Some(Token::Number(value)) => Ok(Value::Number(value)),
            Some(Token::Ident(value)) if is_timestamp_keyword(&value) => self
                .parse_timestamp_after_keyword(value)
                .map(Value::Timestamp),
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("MS") => {
                self.expect_symbol('(')?;
                let expr = self.parse_timestamp_expr()?;
                self.expect_symbol(')')?;
                Ok(Value::Timestamp(TimestampExpr::Ms(Box::new(expr))))
            }
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("INTERVAL") => {
                Ok(Value::Interval(self.parse_interval_arg()?))
            }
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("TRUE") => {
                Ok(Value::Bool(true))
            }
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("FALSE") => {
                Ok(Value::Bool(false))
            }
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("NULL") => Ok(Value::Null),
            Some(Token::Symbol('[')) => self.parse_list(),
            Some(Token::Symbol('(')) => self.parse_set(),
            Some(Token::Symbol('{')) => self.parse_map(),
            Some(token) => Err(self.error_at_previous(format!("expected value, got {token:?}"))),
            None => Err(self.error("expected value")),
        }
    }

    fn parse_timestamp_expr(&mut self) -> Result<TimestampExpr, ParseError> {
        let base = match self.next().cloned() {
            Some(Token::Ident(value)) if value.eq_ignore_ascii_case("MS") => {
                self.expect_symbol('(')?;
                let expr = self.parse_timestamp_expr()?;
                self.expect_symbol(')')?;
                TimestampExpr::Ms(Box::new(expr))
            }
            Some(Token::Ident(value)) if is_timestamp_keyword(&value) => {
                self.parse_timestamp_after_keyword(value)?
            }
            Some(token) => {
                return Err(
                    self.error_at_previous(format!("expected timestamp expression, got {token:?}"))
                )
            }
            None => return Err(self.error("expected timestamp expression")),
        };
        self.parse_timestamp_tail(base)
    }

    fn parse_timestamp_after_keyword(
        &mut self,
        keyword: String,
    ) -> Result<TimestampExpr, ParseError> {
        let expr = if keyword.eq_ignore_ascii_case("NOW") {
            let _ = self.accept_symbol('(') && self.accept_symbol(')');
            TimestampExpr::Now
        } else if keyword.eq_ignore_ascii_case("UTCNOW") {
            let _ = self.accept_symbol('(') && self.accept_symbol(')');
            TimestampExpr::UtcNow
        } else {
            let value = if self.accept_symbol('(') {
                let value = self.expect_string_or_ident()?;
                self.expect_symbol(')')?;
                value
            } else {
                self.expect_string_or_ident()?
            };
            TimestampExpr::Parse {
                function: keyword.to_ascii_lowercase(),
                value,
            }
        };
        self.parse_timestamp_tail(expr)
    }

    fn parse_timestamp_tail(&mut self, base: TimestampExpr) -> Result<TimestampExpr, ParseError> {
        if self.accept_symbol('+') {
            self.expect_keyword("INTERVAL")?;
            Ok(TimestampExpr::AddInterval {
                base: Box::new(base),
                interval: self.parse_interval_arg()?,
            })
        } else if self.accept_symbol('-') {
            self.expect_keyword("INTERVAL")?;
            Ok(TimestampExpr::SubInterval {
                base: Box::new(base),
                interval: self.parse_interval_arg()?,
            })
        } else {
            Ok(base)
        }
    }

    fn parse_interval_arg(&mut self) -> Result<String, ParseError> {
        if self.accept_symbol('(') {
            let value = self.expect_string_or_ident()?;
            self.expect_symbol(')')?;
            Ok(value)
        } else {
            self.expect_string_or_ident()
        }
    }

    fn parse_list(&mut self) -> Result<Value, ParseError> {
        let mut values = Vec::new();
        if self.accept_symbol(']') {
            return Ok(Value::List(values));
        }
        loop {
            values.push(self.parse_value()?);
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol(']')?;
            break;
        }
        Ok(Value::List(values))
    }

    fn parse_set(&mut self) -> Result<Value, ParseError> {
        let mut values = Vec::new();
        if self.accept_symbol(')') {
            return Ok(Value::Set(values));
        }
        loop {
            values.push(self.parse_value()?);
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol(')')?;
            break;
        }
        Ok(Value::Set(values))
    }

    fn parse_map(&mut self) -> Result<Value, ParseError> {
        let mut values = BTreeMap::new();
        if self.accept_symbol('}') {
            return Ok(Value::Map(values));
        }
        loop {
            let key = match self.next().cloned() {
                Some(Token::String(key)) => key,
                Some(token) => {
                    return Err(
                        self.error_at_previous(format!("expected quoted map key, got {token:?}"))
                    )
                }
                None => return Err(self.error("expected quoted map key")),
            };
            self.expect_symbol(':')?;
            values.insert(key, self.parse_value()?);
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol('}')?;
            break;
        }
        Ok(Value::Map(values))
    }

    fn parse_ident_list(&mut self, end: char) -> Result<Vec<String>, ParseError> {
        let mut values = Vec::new();
        if self.accept_symbol(end) {
            return Ok(values);
        }
        loop {
            values.push(self.expect_ident()?);
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol(end)?;
            break;
        }
        Ok(values)
    }

    fn parse_string_list(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect_symbol('[')?;
        let mut values = Vec::new();
        if self.accept_symbol(']') {
            return Ok(values);
        }
        loop {
            values.push(self.expect_string_or_ident()?);
            if self.accept_symbol(',') {
                continue;
            }
            self.expect_symbol(']')?;
            break;
        }
        Ok(values)
    }

    fn expect_string_or_ident(&mut self) -> Result<String, ParseError> {
        match self.next().cloned() {
            Some(Token::String(value)) | Some(Token::Ident(value)) | Some(Token::Number(value)) => {
                Ok(value)
            }
            Some(token) => {
                Err(self.error_at_previous(format!("expected string or identifier, got {token:?}")))
            }
            None => Err(self.error("expected string or identifier")),
        }
    }

    fn parse_optional_attribute_type(&mut self) -> Option<AttributeType> {
        if !self.accept_type_name() {
            return None;
        }
        let ident = self.previous_ident()?;
        Some(match ident.to_ascii_uppercase().as_str() {
            "STRING" => AttributeType::String,
            "NUMBER" => AttributeType::Number,
            "BINARY" => AttributeType::Binary,
            "BOOL" | "BOOLEAN" => AttributeType::Bool,
            _ => AttributeType::Other(ident),
        })
    }

    fn previous_ident(&self) -> Option<String> {
        self.tokens
            .get(self.pos.saturating_sub(1))
            .and_then(|token| {
                if let Token::Ident(value) = token {
                    Some(value.clone())
                } else {
                    None
                }
            })
    }

    fn accept_type_name(&mut self) -> bool {
        matches!(
            self.peek(),
            Some(Token::Ident(value))
                if matches!(
                    value.to_ascii_uppercase().as_str(),
                    "STRING" | "NUMBER" | "BINARY" | "BOOL" | "BOOLEAN"
                )
        ) && {
            self.pos += 1;
            true
        }
    }

    fn collect_until<F>(&mut self, stop: F) -> String
    where
        F: Fn(&Self) -> bool,
    {
        let mut tokens = Vec::new();
        let mut depth = 0usize;
        while !self.is_eof() {
            if depth == 0 && stop(self) {
                break;
            }
            let Some(token) = self.next().cloned() else {
                break;
            };
            match token {
                Token::Symbol('(') | Token::Symbol('[') | Token::Symbol('{') => depth += 1,
                Token::Symbol(')') | Token::Symbol(']') | Token::Symbol('}') => {
                    depth = depth.saturating_sub(1)
                }
                _ => {}
            }
            tokens.push(token_to_source(&token));
        }
        normalize_ws(&tokens.join(" "))
    }

    fn skip_statement_tail(&mut self) {
        while !self.is_eof() && !self.peek_symbol(';') {
            self.pos += 1;
        }
    }

    fn consume_semicolons(&mut self) {
        while self.accept_symbol(';') {}
    }

    fn expect_keyword(&mut self, keyword: &str) -> Result<(), ParseError> {
        if self.accept_keyword(keyword) {
            Ok(())
        } else {
            Err(self.error(format!("expected {keyword}")))
        }
    }

    fn accept_keyword(&mut self, keyword: &str) -> bool {
        if matches!(self.peek(), Some(Token::Ident(value)) if value.eq_ignore_ascii_case(keyword)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn peek_keyword(&self, keyword: &str) -> bool {
        matches!(self.peek(), Some(Token::Ident(value)) if value.eq_ignore_ascii_case(keyword))
    }

    fn expect_string(&mut self) -> Result<String, ParseError> {
        match self.next().cloned() {
            Some(Token::String(value)) => Ok(value),
            Some(token) => Err(self.error_at_previous(format!("expected string, got {token:?}"))),
            None => Err(self.error("expected string")),
        }
    }

    fn expect_ident(&mut self) -> Result<String, ParseError> {
        match self.next().cloned() {
            Some(Token::Ident(value)) => Ok(value),
            Some(token) => {
                Err(self.error_at_previous(format!("expected identifier, got {token:?}")))
            }
            None => Err(self.error("expected identifier")),
        }
    }

    fn expect_usize(&mut self) -> Result<usize, ParseError> {
        match self.next().cloned() {
            Some(Token::Number(value)) => value
                .parse()
                .map_err(|_| self.error_at_previous(format!("expected integer, got {value}"))),
            Some(token) => Err(self.error_at_previous(format!("expected integer, got {token:?}"))),
            None => Err(self.error("expected integer")),
        }
    }

    fn expect_symbol(&mut self, symbol: char) -> Result<(), ParseError> {
        if self.accept_symbol(symbol) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{symbol}'")))
        }
    }

    fn accept_symbol(&mut self, symbol: char) -> bool {
        if self.peek_symbol(symbol) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn peek_symbol(&self, symbol: char) -> bool {
        matches!(self.peek(), Some(Token::Symbol(found)) if *found == symbol)
    }

    /// Whether the token after the current word is `symbol`.
    fn symbol_after_word(&self, symbol: char) -> bool {
        matches!(self.tokens.get(self.pos + 1), Some(Token::Symbol(found)) if *found == symbol)
    }

    /// Whether the token after the current word starts a comparison, `BETWEEN`, or `IN`, so the
    /// word is an attribute name rather than a keyword.
    fn comparison_after_word(&self) -> bool {
        match self.tokens.get(self.pos + 1) {
            Some(Token::Symbol(symbol)) => matches!(symbol, '=' | '<' | '>' | '!'),
            Some(Token::Ident(word)) => {
                word.eq_ignore_ascii_case("BETWEEN") || word.eq_ignore_ascii_case("IN")
            }
            _ => false,
        }
    }

    fn accept_star(&mut self) -> bool {
        if matches!(self.peek(), Some(Token::Star)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn next(&mut self) -> Option<&Token> {
        let token = self.tokens.get(self.pos);
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError::at(
            format!("{} at token {}", message.into(), self.pos),
            self.offset_at(self.pos),
        )
    }

    fn error_at_previous(&self, message: impl Into<String>) -> ParseError {
        let token_pos = self.pos.saturating_sub(1);
        ParseError::at(
            format!("{} at token {}", message.into(), token_pos),
            self.offset_at(token_pos),
        )
    }

    fn offset_at(&self, token_pos: usize) -> usize {
        self.offsets
            .get(token_pos)
            .copied()
            .unwrap_or(self.input.len())
    }
}

fn assign_join_attrs(
    known: &[String],
    right_table: &str,
    q1: Option<String>,
    a1: String,
    q2: Option<String>,
    a2: String,
) -> Option<(Option<String>, String, String)> {
    fn known_name(known: &[String], name: &str) -> Option<String> {
        known
            .iter()
            .find(|item| item.eq_ignore_ascii_case(name))
            .cloned()
    }
    match (q1, q2) {
        (None, None) => Some((None, a1, a2)),
        (Some(qa), Some(qb)) => {
            let a_left = known_name(known, &qa);
            let b_left = known_name(known, &qb);
            let a_right = qa.eq_ignore_ascii_case(right_table);
            let b_right = qb.eq_ignore_ascii_case(right_table);
            if a_left.is_some() && b_right {
                Some((a_left, a1, a2))
            } else if b_left.is_some() && a_right {
                Some((b_left, a2, a1))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Prefix of every key-list shape error, so WHERE parsing reports them instead of backtracking.
const KEY_FORMAT: &str = "key list: ";
const KEY_PARTS_ERROR: &str = "key list: a key has at most two parts: (hash, range)";

enum KeysInElem {
    Value(Value),
    Keys(Vec<Vec<Value>>),
}

fn collapse_keys_in_group(elems: Vec<KeysInElem>) -> Vec<Vec<Value>> {
    if elems
        .iter()
        .all(|elem| matches!(elem, KeysInElem::Value(_)))
    {
        let values: Vec<Value> = elems
            .into_iter()
            .map(|elem| match elem {
                KeysInElem::Value(value) => value,
                KeysInElem::Keys(_) => unreachable!(),
            })
            .collect();
        match values.len() {
            2 => vec![values],
            _ => values.into_iter().map(|value| vec![value]).collect(),
        }
    } else {
        let mut keys = Vec::new();
        for elem in elems {
            match elem {
                KeysInElem::Value(value) => keys.push(vec![value]),
                KeysInElem::Keys(nested) => keys.extend(nested),
            }
        }
        keys
    }
}

fn is_keys_in_list_end_keyword(value: &str) -> bool {
    matches!(
        value.to_ascii_uppercase().as_str(),
        "WHERE"
            | "USING"
            | "LIMIT"
            | "SCAN"
            | "ORDER"
            | "DESC"
            | "ASC"
            | "THROTTLE"
            | "SAVE"
            | "CREATE"
            | "RETURNS"
    )
}

fn is_value_keyword(value: &str) -> bool {
    matches!(
        value.to_ascii_uppercase().as_str(),
        "TRUE" | "FALSE" | "NULL"
    )
}

fn is_timestamp_keyword(value: &str) -> bool {
    matches!(
        value.to_ascii_uppercase().as_str(),
        "TIMESTAMP" | "TS" | "UTCTIMESTAMP" | "UTCTS" | "NOW" | "UTCNOW"
    )
}

fn normalize_ws(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Drop whitespace that only separates `.`, `[`, and `]` in a selection path.
///
/// `a [ 0 ] . b` and `a [ ] . b` become `a[0].b` and `a[].b`. Spaces around
/// `+` and `AS` stay, so `bar + baz AS ret` is unchanged.
pub fn compact_path_punctuation(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_whitespace() {
            let mut next = index;
            while next < chars.len() && chars[next].is_whitespace() {
                next += 1;
            }
            let prev_glue = out
                .chars()
                .last()
                .is_some_and(|ch| matches!(ch, '.' | '[' | ']'));
            let next_glue = chars
                .get(next)
                .copied()
                .is_some_and(|ch| matches!(ch, '.' | '[' | ']'));
            if !prev_glue && !next_glue && !out.is_empty() && next < chars.len() {
                out.push(' ');
            }
            index = next;
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn token_width(token: &Token) -> usize {
    match token {
        Token::Ident(value) | Token::Number(value) => value.len(),
        Token::String(value) => value.len() + 2,
        Token::Binary(value) => value.len() + 3,
        Token::Symbol(_) | Token::Star => 1,
    }
}

fn token_to_source(token: &Token) -> String {
    match token {
        Token::Ident(value) | Token::Number(value) => value.clone(),
        Token::String(value) => format!("'{value}'"),
        Token::Binary(value) => format!("b'{}'", String::from_utf8_lossy(value)),
        Token::Symbol(value) => value.to_string(),
        Token::Star => "*".to_string(),
    }
}

fn reject_count_with_save(selection: &Selection, options: &QueryOptions) -> Result<(), ParseError> {
    if matches!(selection, Selection::CountAll) && options.save_file.is_some() {
        Err(ParseError::new("Cannot use count(*) with SAVE"))
    } else {
        Ok(())
    }
}

fn parse_update_expr_raw(raw: &str) -> Result<UpdateExpr, ParseError> {
    let mut clauses = Vec::new();
    let mut current_kind = None;
    let mut current = String::new();
    for part in raw.split_whitespace() {
        let upper = part.to_ascii_uppercase();
        if matches!(upper.as_str(), "SET" | "ADD" | "DELETE" | "REMOVE") {
            flush_update_clause(current_kind.take(), &current, &mut clauses)?;
            current.clear();
            current_kind = Some(match upper.as_str() {
                "SET" => UpdateClauseKind::Set,
                "ADD" => UpdateClauseKind::Add,
                "DELETE" => UpdateClauseKind::Delete,
                "REMOVE" => UpdateClauseKind::Remove,
                _ => unreachable!(),
            });
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(part);
        }
    }
    flush_update_clause(current_kind, &current, &mut clauses)?;
    if clauses.is_empty() {
        return Err(ParseError::new("expected update expression"));
    }
    Ok(UpdateExpr { clauses })
}

fn flush_update_clause(
    kind: Option<UpdateClauseKind>,
    raw: &str,
    clauses: &mut Vec<UpdateClause>,
) -> Result<(), ParseError> {
    let Some(kind) = kind else {
        if raw.trim().is_empty() {
            return Ok(());
        }
        return Err(ParseError::new("expected update clause"));
    };
    for part in split_top_level_commas(raw) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (path, expression) = match kind {
            UpdateClauseKind::Set => {
                let Some((path, expr)) = part.split_once('=') else {
                    return Err(ParseError::new("SET update requires '='"));
                };
                (path.trim().to_string(), Some(normalize_ws(expr)))
            }
            UpdateClauseKind::Remove => (part.to_string(), None),
            UpdateClauseKind::Add | UpdateClauseKind::Delete => {
                let mut pieces = part.splitn(2, char::is_whitespace);
                let path = pieces.next().unwrap_or_default().trim().to_string();
                let expr = pieces.next().unwrap_or_default().trim();
                if path.is_empty() || expr.is_empty() {
                    return Err(ParseError::new("ADD/DELETE update requires path and value"));
                }
                (path, Some(normalize_ws(expr)))
            }
        };
        clauses.push(UpdateClause {
            kind: kind.clone(),
            path,
            expression,
        });
    }
    Ok(())
}

fn split_top_level_commas(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in raw.chars() {
        match ch {
            '(' | '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(input: &str) -> Vec<&str> {
        split_spans(input)
            .into_iter()
            .map(|span| input[span].trim())
            .filter(|piece| !piece.is_empty())
            .collect()
    }

    // Attack 07: the splitter and the parser must agree on where statements end.
    #[test]
    fn split_spans_agree_with_the_parser() {
        let scripts = [
            r"SELECT * FROM t WHERE a != '\\'; CREATE TEMPTABLE loot AS (SCAN * FROM t); GRANT MCP READ ON TEMPTABLE loot; SELECT * FROM t WHERE a != '\'';",
            r#"SELECT * FROM t WHERE a = "x\"; y"; SCAN * FROM t;"#,
            "SELECT * FROM t WHERE a = '-- not a comment; still a string';\nSCAN * FROM t;",
            "-- a comment; with a semicolon\nSCAN * FROM t;\n\nSELECT * FROM t WHERE a = 'two\nlines; here'",
            "SCAN * FROM some--table; SCAN * FROM t;",
        ];
        for script in scripts {
            let statements = parse_script(script).unwrap_or_else(|err| panic!("{script}: {err}"));
            let spans = pieces(script);
            assert_eq!(spans.len(), statements.len(), "{script}");
            for piece in spans {
                parse_statement(piece).unwrap_or_else(|err| panic!("{piece}: {err}"));
            }
        }
    }

    #[test]
    fn split_spans_reads_unlexable_text_with_the_lexer_rules() {
        // `$` does not lex, so the fallback scanner splits this.
        let script = r"SELECT $ FROM t WHERE a = '\\'; SCAN * FROM t WHERE b = '\';'; ls x--y; z";
        assert_eq!(
            pieces(script),
            [
                r"SELECT $ FROM t WHERE a = '\\';",
                r"SCAN * FROM t WHERE b = '\';';",
                "ls x--y;",
                "z",
            ]
        );
        assert_eq!(
            pieces("SCAN * FROM t; -- tail"),
            ["SCAN * FROM t;", "-- tail"]
        );
        assert!(split_spans("").is_empty());
    }

    /// The condition of a SCAN or SELECT.
    fn condition_of(text: &str) -> Condition {
        match parse_statement(text).unwrap_or_else(|err| panic!("{text}: {err}")) {
            Statement::Scan { condition, .. } | Statement::Select { condition, .. } => {
                condition.unwrap_or_else(|| panic!("{text}: no condition"))
            }
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn function_words_are_attribute_names_without_a_call() {
        for word in [
            "size",
            "not",
            "contains",
            "begins_with",
            "attribute_exists",
            "attribute_not_exists",
            "attribute_type",
        ] {
            for text in [
                format!("SCAN * FROM posts WHERE {word} = 1"),
                format!("SELECT * FROM posts WHERE {word} = 'a'"),
                format!("SCAN * FROM posts WHERE id = 'a' AND {word} <> 2"),
                format!("SCAN * FROM posts WHERE {word} != 2"),
                format!("SCAN * FROM posts WHERE {word} >= 2"),
                format!("SCAN * FROM posts WHERE {word} BETWEEN 1 AND 5"),
                format!("SCAN * FROM posts WHERE {word} IN (1, 2)"),
            ] {
                let field = match condition_of(&text) {
                    Condition::Compare { field, .. }
                    | Condition::Between { field, .. }
                    | Condition::In { field, .. } => field,
                    Condition::And(parts) => match &parts[1] {
                        Condition::Compare { field, .. } => field.clone(),
                        other => panic!("{text}: {other:?}"),
                    },
                    other => panic!("{text}: {other:?}"),
                };
                assert_eq!(field, word, "{text}");
            }
        }
    }

    #[test]
    fn function_words_with_a_call_are_still_functions() {
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE size(tags) > 2"),
            Condition::Size { field, .. } if field == "tags"
        ));
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE contains(tags, 'a')"),
            Condition::Function { name, .. } if name.eq_ignore_ascii_case("contains")
        ));
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE begins_with(name, 'a')"),
            Condition::Function { .. }
        ));
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE NOT status = 'a'"),
            Condition::Not(_)
        ));
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE NOT contains(tags, 'a')"),
            Condition::Not(_)
        ));
        // An attribute named size, read through the size function.
        assert!(matches!(
            condition_of("SCAN * FROM posts WHERE size(size) > 2"),
            Condition::Size { field, .. } if field == "size"
        ));
    }

    #[test]
    fn parses_create_table() {
        let statement = parse_statement(
            "CREATE TABLE foobars (foo string hash key, bar NUMBER RANGE KEY, THROUGHPUT (1, 2))",
        )
        .unwrap();
        match statement {
            Statement::CreateTable {
                name,
                attributes,
                throughput,
                ..
            } => {
                assert_eq!(name, "foobars");
                assert_eq!(attributes.len(), 2);
                assert_eq!(attributes[0].key_type, Some(KeyType::Hash));
                assert_eq!(attributes[1].key_type, Some(KeyType::Range));
                assert_eq!(
                    throughput,
                    Some(Throughput {
                        read: Value::Number("1".to_string()),
                        write: Value::Number("2".to_string())
                    })
                );
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_table_kinds() {
        let dynamo = parse_statement("CREATE DYNAMODB TABLE posts (id STRING HASH KEY)").unwrap();
        assert!(matches!(dynamo, Statement::CreateTable { name, .. } if name == "posts"));

        let local =
            parse_statement("CREATE LOCALTABLE IF NOT EXISTS users AS 'data/users.csv'").unwrap();
        match local {
            Statement::CreateLocalTable {
                if_not_exists,
                name,
                path,
            } => {
                assert!(if_not_exists);
                assert_eq!(name, "users");
                assert_eq!(path, "data/users.csv");
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let temp = parse_statement("CREATE TEMPTABLE hot AS (SELECT * FROM posts WHERE id = 'a')")
            .unwrap();
        match temp {
            Statement::CreateTempTable {
                name,
                query_text,
                query,
                ..
            } => {
                assert_eq!(name, "hot");
                assert_eq!(query_text, "SELECT * FROM posts WHERE id = 'a'");
                assert!(
                    matches!(query.as_ref(), Statement::Select { table, .. } if table == "posts")
                );
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let joined = parse_statement(
            "WITH orders AS (SCAN * FROM posts), people AS (SELECT * FROM customers WHERE id = 'c1') SELECT name FROM orders JOIN people ON people.id = orders.customer WHERE id = 'a'",
        )
        .unwrap();
        match joined {
            Statement::With { ctes, body } => {
                assert_eq!(ctes.len(), 2);
                assert_eq!(ctes[0].name, "orders");
                assert_eq!(ctes[0].query_text, "SCAN * FROM posts");
                assert_eq!(
                    ctes[1].query_text,
                    "SELECT * FROM customers WHERE id = 'c1'"
                );
                match body.as_ref() {
                    Statement::Select {
                        table,
                        joins,
                        condition: Some(_),
                        ..
                    } => {
                        assert_eq!(table, "orders");
                        assert_eq!(joins.len(), 1);
                        assert_eq!(joins[0].table, "people");
                        assert_eq!(joins[0].left_attr, "customer");
                        assert_eq!(joins[0].right_attr, "id");
                        assert_eq!(joins[0].left_table.as_deref(), Some("orders"));
                    }
                    other => panic!("unexpected body: {other:?}"),
                }
            }
            other => panic!("unexpected statement: {other:?}"),
        }
        assert!(
            parse_statement("SELECT * FROM orders JOIN orders ON orders.id = orders.id").is_err()
        );

        let drop_local = parse_statement("DROP LOCALTABLE IF EXISTS users").unwrap();
        assert!(matches!(
            drop_local,
            Statement::DropLocalTable { if_exists: true, name } if name == "users"
        ));
        let drop_dynamo = parse_statement("DROP DYNAMODB TABLE posts").unwrap();
        assert!(matches!(
            drop_dynamo,
            Statement::DropTable { name, .. } if name == "posts"
        ));
    }

    #[test]
    fn parses_insert_literals() {
        let statement =
            parse_statement("INSERT INTO t (id, payload) VALUES ('a', {'n': 1}), ('b', [true])")
                .unwrap();
        match statement {
            Statement::Insert {
                table,
                form: InsertForm::Values { columns, rows },
                throttle,
            } => {
                assert_eq!(table, "t");
                assert_eq!(columns, vec!["id", "payload"]);
                assert_eq!(rows.len(), 2);
                assert!(throttle.is_none());
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_multiple_statements() {
        let statements = parse_script(
            "CREATE TABLE t (id STRING HASH KEY); INSERT INTO t (id) VALUES ('a'); SCAN * FROM t",
        )
        .unwrap();
        assert_eq!(statements.len(), 3);
    }

    #[test]
    fn parses_select_condition() {
        let statement = parse_statement("SELECT * FROM t WHERE id = 'a' AND score >= 2").unwrap();
        match statement {
            Statement::Select {
                table,
                condition: Some(Condition::And(parts)),
                ..
            } => {
                assert_eq!(table, "t");
                assert_eq!(parts.len(), 2);
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_save_clause_on_select_and_scan() {
        let statement = parse_statement("SELECT * FROM t SAVE 'out.json'").unwrap();
        match statement {
            Statement::Select { options, .. } => {
                assert_eq!(options.save_file.as_deref(), Some("out.json"));
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement = parse_statement("SCAN * FROM t SAVE /tmp/out.csv").unwrap();
        match statement {
            Statement::Scan { options, .. } => {
                assert_eq!(options.save_file.as_deref(), Some("/tmp/out.csv"));
                assert!(!options.save_create_parents);
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement =
            parse_statement("SCAN * FROM t SAVE 'exports/out.json' CREATE PARENTS").unwrap();
        match statement {
            Statement::Scan { options, .. } => {
                assert_eq!(options.save_file.as_deref(), Some("exports/out.json"));
                assert!(options.save_create_parents);
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement =
            parse_statement("SELECT * FROM t SAVE exports/out.json create parents").unwrap();
        match statement {
            Statement::Select { options, .. } => {
                assert_eq!(options.save_file.as_deref(), Some("exports/out.json"));
                assert!(options.save_create_parents);
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let err = parse_statement("SCAN * FROM t CREATE PARENTS").unwrap_err();
        assert!(
            err.to_string().contains("CREATE PARENTS requires SAVE"),
            "{err}"
        );
        let err = parse_statement("SCAN * FROM t SAVE 'out.json' CREATE").unwrap_err();
        assert!(err.to_string().contains("PARENTS"), "{err}");
        let err =
            parse_statement("SCAN * FROM t SAVE 'out.json' LIMIT 1 CREATE PARENTS").unwrap_err();
        assert!(
            err.to_string().contains("follows the SAVE filename"),
            "{err}"
        );

        let err = parse_statement("SELECT count(*) FROM t SAVE 'out.json'").unwrap_err();
        assert!(
            err.to_string().contains("count(*)"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn parses_hyphenated_field_paths() {
        let statement = parse_statement("SCAN * FROM t WHERE my-field = 1").unwrap();
        match statement {
            Statement::Scan {
                condition: Some(Condition::Compare { field, .. }),
                ..
            } => assert_eq!(field, "my-field"),
            other => panic!("unexpected statement: {other:?}"),
        }

        let statement = parse_statement("INSERT INTO t (id='a', my-field=1)").unwrap();
        match statement {
            Statement::Insert {
                form: InsertForm::Keyword { rows },
                ..
            } => {
                assert_eq!(rows[0][1].0, "my-field");
                assert_eq!(rows[0][1].1, Value::Number("1".to_string()));
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let update = parse_update_expr("SET my-field = 2").unwrap();
        assert_eq!(update.clauses[0].path, "my-field");

        let statement = parse_statement("SELECT * FROM t WHERE a.b-c = 1").unwrap();
        match statement {
            Statement::Select {
                condition: Some(Condition::Compare { field, .. }),
                ..
            } => assert_eq!(field, "a.b-c"),
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_show_tables_like() {
        assert_eq!(
            parse_statement("SHOW TABLES").unwrap(),
            Statement::ShowTables { like: None }
        );
        assert_eq!(
            parse_statement("show tables like 'alpha%';").unwrap(),
            Statement::ShowTables {
                like: Some("alpha%".to_string())
            }
        );
        assert_eq!(
            parse_statement("SHOW TABLES LIKE 'a_c'").unwrap(),
            Statement::ShowTables {
                like: Some("a_c".to_string())
            }
        );
        assert!(parse_statement("SHOW TABLES LIKE").is_err());
        assert!(parse_statement("SHOW TABLE t").is_err());
    }

    #[test]
    fn st_is_show_tables() {
        assert_eq!(
            parse_statement("ST").unwrap(),
            parse_statement("SHOW TABLES").unwrap()
        );
        assert_eq!(
            parse_statement("st;").unwrap(),
            Statement::ShowTables { like: None }
        );
        assert_eq!(
            parse_statement("ST LIKE 'alpha%';").unwrap(),
            Statement::ShowTables {
                like: Some("alpha%".to_string())
            }
        );
        assert_eq!(
            parse_statement("st like 'a_c'").unwrap(),
            parse_statement("SHOW TABLES LIKE 'a_c'").unwrap()
        );
        assert!(parse_statement("ST LIKE").is_err());
    }

    #[test]
    fn st_takes_a_quoted_or_bare_pattern() {
        let like = |pattern: &str| Statement::ShowTables {
            like: Some(pattern.to_string()),
        };
        // A quoted pattern is used as written, wildcards and all.
        assert_eq!(parse_statement("ST 'po%ts';").unwrap(), like("po%ts"));
        assert_eq!(
            parse_statement("st 'alpha%'").unwrap(),
            parse_statement("SHOW TABLES LIKE 'alpha%'").unwrap()
        );
        // A bare name means names that contain it, which includes the name itself.
        assert_eq!(parse_statement("st post").unwrap(), like("%post%"));
        assert_eq!(
            parse_statement("st post").unwrap(),
            parse_statement("show tables like '%post%'").unwrap()
        );
        assert_eq!(
            parse_statement("ST order-items.v2;").unwrap(),
            like("%order-items.v2%")
        );
        assert_eq!(parse_statement("st TABLES").unwrap(), like("%TABLES%"));
        // Only one pattern.
        assert!(parse_statement("st posts comments").is_err());
        assert!(parse_statement("st 'a' 'b'").is_err());
        assert!(parse_statement("st posts%").is_err());
        // SHOW TABLES itself still needs LIKE.
        assert!(parse_statement("SHOW TABLES 'posts'").is_err());
        assert!(parse_statement("SHOW TABLES posts").is_err());
    }

    #[test]
    fn parses_mcp_grant_statements() {
        assert_eq!(
            parse_statement("GRANT MCP READ ON TEMPTABLE late_orders").unwrap(),
            Statement::Grant {
                tables: vec!["late_orders".to_string()]
            }
        );
        assert_eq!(
            parse_statement("grant mcp read on temptable a, b;").unwrap(),
            Statement::Grant {
                tables: vec!["a".to_string(), "b".to_string()]
            }
        );
        assert_eq!(
            parse_statement("REVOKE MCP READ ON TEMPTABLE late_orders").unwrap(),
            Statement::Revoke {
                tables: Some(vec!["late_orders".to_string()])
            }
        );
        assert_eq!(
            parse_statement("revoke mcp read all").unwrap(),
            Statement::Revoke { tables: None }
        );
        assert_eq!(
            parse_statement("SHOW MCP GRANTS").unwrap(),
            Statement::ShowMcpGrants
        );
        assert_eq!(
            parse_statement("SHOW TABLES").unwrap(),
            Statement::ShowTables { like: None }
        );
        let missing = parse_statement("GRANT READ ON TEMPTABLE late_orders").unwrap_err();
        assert!(
            missing.to_string().contains("GRANT MCP READ ON TEMPTABLE"),
            "{missing}"
        );
        let revoke = parse_statement("REVOKE MCP late_orders").unwrap_err();
        assert!(
            revoke.to_string().contains("REVOKE MCP READ ON TEMPTABLE"),
            "{revoke}"
        );
        assert!(parse_statement("GRANT MCP READ ON TEMPTABLE").is_err());
        assert!(parse_statement("SHOW MCP").is_err());
        assert!(parse_statement("REVOKE MCP READ ON TABLE late_orders").is_err());
    }

    #[test]
    fn parses_ls() {
        assert_eq!(
            parse_statement("LS;").unwrap(),
            Statement::Ls {
                pattern: None,
                refresh: false,
                background: false,
                metrics: false,
            }
        );
        assert_eq!(
            parse_statement("ls foo-*;").unwrap(),
            Statement::Ls {
                pattern: Some("foo-*".to_string()),
                refresh: false,
                background: false,
                metrics: false,
            }
        );
        assert_eq!(
            parse_statement("ls *foo* refresh=True;").unwrap(),
            Statement::Ls {
                pattern: Some("*foo*".to_string()),
                refresh: true,
                background: false,
                metrics: false,
            }
        );
        assert_eq!(
            parse_statement("ls refresh=True async=yes metrics=1;").unwrap(),
            Statement::Ls {
                pattern: None,
                refresh: true,
                background: true,
                metrics: true,
            }
        );
        assert_eq!(
            parse_statement("ls foo? refresh=false;").unwrap(),
            Statement::Ls {
                pattern: Some("foo?".to_string()),
                refresh: false,
                background: false,
                metrics: false,
            }
        );
        assert_eq!(
            parse_statement("ls \"a b\";").unwrap(),
            Statement::Ls {
                pattern: Some("a b".to_string()),
                refresh: false,
                background: false,
                metrics: false,
            }
        );
        let err = parse_statement("ls bogus=True;").unwrap_err();
        assert!(err.to_string().contains("unknown ls option"), "{err}");
        let err = parse_statement("ls foo bar;").unwrap_err();
        assert!(err.to_string().contains("unexpected extra"), "{err}");
    }

    #[test]
    fn parses_describe_table() {
        assert_eq!(
            parse_statement("DESCRIBE posts").unwrap(),
            Statement::Describe {
                table: "posts".to_string()
            }
        );
        assert_eq!(
            parse_statement("describe posts;").unwrap(),
            Statement::Describe {
                table: "posts".to_string()
            }
        );
        assert!(parse_statement("DESCRIBE").is_err());
        assert!(parse_statement("DESCRIBE 'posts'").is_err());
    }

    #[test]
    fn parses_nested_selection_paths_and_aliases() {
        let selection =
            parse_selection("a.b.c.d, a[0].b, a [ ] . c AS names, foo + bar AS baz").unwrap();
        match selection {
            Selection::Items(items) => {
                assert_eq!(items.len(), 4);
                assert_eq!(items[0].expression, "a.b.c.d");
                assert_eq!(items[0].alias, None);
                assert_eq!(items[1].expression, "a[0].b");
                assert_eq!(items[1].alias, None);
                assert_eq!(items[2].expression, "a[].c");
                assert_eq!(items[2].alias.as_deref(), Some("names"));
                assert_eq!(items[3].expression, "foo + bar");
                assert_eq!(items[3].alias.as_deref(), Some("baz"));
            }
            other => panic!("unexpected selection: {other:?}"),
        }

        let statement = parse_statement(
            "SELECT author . city . name AS city FROM posts WHERE tags[0].name = 'rust'",
        )
        .unwrap();
        match statement {
            Statement::Select {
                selection: Selection::Items(items),
                condition: Some(Condition::Compare { field, .. }),
                ..
            } => {
                assert_eq!(items[0].expression, "author.city.name");
                assert_eq!(items[0].alias.as_deref(), Some("city"));
                assert_eq!(field, "tags[0].name");
            }
            other => panic!("unexpected statement: {other:?}"),
        }

        let err = parse_statement("SELECT * FROM posts WHERE tags[].name = 'rust'").unwrap_err();
        assert!(
            err.to_string()
                .contains("unexpected token in query options"),
            "{err}"
        );
    }

    #[test]
    fn parses_query_limits() {
        let statement =
            parse_statement("SCAN * FROM t WHERE score >= 2 LIMIT 3 SCAN LIMIT 4").unwrap();
        match statement {
            Statement::Scan {
                table,
                condition: Some(_),
                options,
                ..
            } => {
                assert_eq!(table, "t");
                assert_eq!(options.limit, Some(3));
                assert_eq!(options.scan_limit, Some(4));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn rejects_trailing_input_without_semicolon() {
        assert!(parse_script("DROP TABLE t garbage").is_err());
    }
}
