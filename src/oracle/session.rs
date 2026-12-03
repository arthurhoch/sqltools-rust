mod binds;
mod connect;
mod statistics;

use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
    sync::{OnceLock, atomic::AtomicBool},
    time::Instant,
};

use oracledb::{Connection, Cursor, ToDbValue};
use zeroize::Zeroizing;

use crate::script::{self, Command, TokenKind};

use super::{
    Bind, BindType, Cell, ConnectionReply, Credentials, DdlOptions, Error, Event, PlanNode,
    Profile, Result, Role, SessionInfo, Target, Task, Transaction, check_cancel,
    grid::{Fetch, decode},
    objects,
};

const CURSORS: usize = 8;
const SESSION_TIMEOUT: u64 = 30;
const OUTPUT_BATCH: usize = 16;
const OUTPUT_EVENT_BYTES: usize = 256 * 1024;
const PLAN_NODES: u32 = 4_096;
const QUERY_FETCH_BATCH: usize = 256;

#[derive(Default)]
pub(super) struct Session {
    connection: Option<Connection>,
    info: SessionInfo,
    dictionary: objects::DictionaryAccess,
    object_cache: objects::ObjectCache,
    statistics: statistics::Statistics,
    connection_generation: u64,
    login_user: String,
    instance_name: String,
    defines: BTreeMap<String, String>,
    substitution: Option<bool>,
    binds: BTreeMap<String, Bind>,
    cursors: VecDeque<Fetch>,
    cursor_id: u64,
    last_connection: Option<ConnectionReply>,
}

impl Session {
    pub(super) fn info(&self) -> SessionInfo {
        let mut info = self.info.clone();
        info.can_reconnect = self.last_connection.is_some();
        info.generation = self.connection_generation;
        info.cursors = self.cursors.iter().map(Fetch::id).collect();
        info.substitution = self.substitution.unwrap_or_default();
        info
    }

    pub(super) fn set_bind(&mut self, name: String, value: Bind) {
        self.binds.insert(name, value);
    }

    fn connection(&self) -> Result<&Connection> {
        self.connection.as_ref().ok_or(Error::Offline)
    }

    pub(super) fn run(
        &mut self,
        task: Task,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
        ask: &impl Fn(&str, usize) -> Result<String>,
        ask_connection: &impl Fn(usize) -> Result<ConnectionReply>,
    ) {
        if let Err(error) = self.dispatch(task, cancel, emit, ask, ask_connection) {
            self.report(error, None, emit);
        }
    }

    fn report(&mut self, error: Error, line: Option<usize>, emit: &impl Fn(Event)) {
        if matches!(error, Error::Lost | Error::Timeout) {
            self.clear_session();
        }
        emit(Event::Error {
            line,
            message: error.to_string(),
        });
    }

    fn dispatch(
        &mut self,
        task: Task,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
        ask: &impl Fn(&str, usize) -> Result<String>,
        ask_connection: &impl Fn(usize) -> Result<ConnectionReply>,
    ) -> Result<()> {
        check_cancel(cancel)?;
        match task {
            Task::Connect {
                credentials,
                timeout,
                dbms_output,
            } => self.connect(
                ConnectionReply {
                    credentials,
                    timeout,
                    dbms_output,
                },
                cancel,
                emit,
            )?,
            Task::Reconnect => self.reconnect(cancel, emit)?,
            Task::TestConnection {
                credentials,
                timeout,
            } => {
                let candidate = connect::Candidate::open(
                    &ConnectionReply {
                        credentials,
                        timeout,
                        dbms_output: false,
                    },
                    cancel,
                )?;
                emit(Event::Output(format!(
                    "Connection test succeeded for {}.",
                    candidate.info.schema
                )));
            }
            Task::Disconnect => {
                self.disconnect();
                emit(Event::Output("Disconnected.".into()));
            }
            Task::Ping => {
                self.connection()?.ping()?;
                emit(Event::Output("Oracle session is responding.".into()));
            }
            Task::Transaction(action) => self.transaction(action, emit)?,
            Task::ReadOnly(read_only) => {
                if self.info.pending_transaction {
                    return Err(Error::Input(
                        "Commit or roll back before changing session mode.".into(),
                    ));
                }
                let connection = self.connection()?;
                connection.rollback()?;
                if read_only {
                    connection.execute("SET TRANSACTION READ ONLY", &[])?;
                }
                self.info.read_only = read_only;
                if let Some(request) = &mut self.last_connection {
                    request.credentials.profile.read_only = read_only;
                }
            }
            Task::DbmsOutput(enabled) => self.set_dbms_output(enabled)?,
            Task::SetSubstitution(enabled) => self.substitution = Some(enabled),
            Task::Run {
                source,
                rows,
                start_line,
                statistics,
                halt_on_error,
            } => {
                self.run_script(
                    ScriptRun {
                        source: &source,
                        rows,
                        start_line,
                        statistics,
                        halt_on_error,
                        allow_substitution: true,
                    },
                    cancel,
                    emit,
                    ask,
                    ask_connection,
                );
            }
            Task::Fetch { cursor, rows } => {
                let position = self
                    .cursors
                    .iter()
                    .position(|fetch| fetch.id() == cursor)
                    .ok_or_else(|| {
                        Error::Input("This Oracle cursor has expired. Run the query again.".into())
                    })?;
                let mut fetch = self
                    .cursors
                    .remove(position)
                    .ok_or(Error::Driver("Cursor unavailable."))?;
                let grid = fetch.page(rows, cancel)?;
                if grid.more.is_some() {
                    self.cursors.push_back(fetch);
                }
                emit(Event::Grid(grid));
            }
            Task::Explain(sql) => self.explain(&sql, cancel, emit)?,
            Task::Objects {
                schema,
                filter,
                kind,
            } => {
                self.object_cache.clear();
                emit(Event::Objects(objects::list(
                    self.connection.as_ref().ok_or(Error::Offline)?,
                    &mut self.dictionary,
                    &schema,
                    &filter,
                    &kind,
                    cancel,
                )?));
            }
            Task::Schemas => emit(Event::Schemas(objects::schemas(
                self.connection()?,
                cancel,
            )?)),
            Task::ResolveObject { name } => {
                let resolution = self.object_cache.resolve(
                    self.connection.as_ref().ok_or(Error::Offline)?,
                    &mut self.dictionary,
                    &name,
                    cancel,
                )?;
                emit(Event::ResolvedObject { name, resolution });
            }
            Task::ObjectColumns { object } => {
                let columns = self.object_cache.columns(
                    self.connection.as_ref().ok_or(Error::Offline)?,
                    &mut self.dictionary,
                    &object,
                    cancel,
                )?;
                emit(Event::ObjectColumns { object, columns });
            }
            Task::PrepareObjectAdministration { action, objects } => {
                let text = objects::administration::script(
                    self.connection.as_ref().ok_or(Error::Offline)?,
                    &mut self.dictionary,
                    action,
                    &objects,
                    cancel,
                )?;
                emit(Event::Ddl {
                    title: format!("{} selected objects", action.label()),
                    text,
                });
            }
            Task::RunObjectAdministration {
                source,
                rows,
                statistics,
            } => {
                self.run_script(
                    ScriptRun {
                        source: &source,
                        rows,
                        start_line: 1,
                        statistics,
                        halt_on_error: true,
                        allow_substitution: false,
                    },
                    cancel,
                    emit,
                    ask,
                    ask_connection,
                );
            }
            Task::Describe(object) => {
                let details = objects::describe(
                    self.connection.as_ref().ok_or(Error::Offline)?,
                    &mut self.dictionary,
                    object,
                    cancel,
                )?;
                self.object_cache.remember_description(&details);
                emit(Event::Object(details));
            }
            Task::RecycleBin => emit(Event::Grid(objects::recycle_bin(
                self.connection()?,
                cancel,
            )?)),
            Task::Ddl(objects) => self.extract_ddl(&objects, None, cancel, emit)?,
            Task::DdlWithOptions { objects, options } => {
                self.extract_ddl(&objects, Some(options), cancel, emit)?
            }
            Task::TransformTable(object) => {
                let text = objects::transformation_script(self.connection()?, &object, cancel)?;
                emit(Event::Ddl {
                    title: format!("Transform {}", object.name),
                    text,
                });
            }
        }
        Ok(())
    }

    fn connect(
        &mut self,
        request: ConnectionReply,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let candidate = connect::Candidate::open(&request, cancel)?;
        check_cancel(cancel)?;
        self.activate(candidate, emit);
        self.last_connection = Some(request);
        Ok(())
    }

    fn reconnect(&mut self, cancel: &AtomicBool, emit: &impl Fn(Event)) -> Result<()> {
        if self.info.pending_transaction {
            return Err(Error::Input(
                "Commit or roll back before reconnecting.".into(),
            ));
        }
        let request = self
            .last_connection
            .as_ref()
            .ok_or_else(|| Error::Input("Open a connection before reconnecting.".into()))?;
        let candidate = connect::Candidate::open(request, cancel)?;
        check_cancel(cancel)?;
        self.activate(candidate, emit);
        Ok(())
    }

    fn activate(&mut self, candidate: connect::Candidate, emit: &impl Fn(Event)) {
        self.clear_session();
        self.connection = Some(candidate.connection);
        self.login_user = candidate.login_user;
        self.instance_name = candidate.instance_name;
        self.info = candidate.info;
        self.reset_connection_defines();
        emit(Event::Output(format!("Connected as {}.", self.info.schema)));
    }

    fn disconnect(&mut self) {
        self.last_connection.take();
        self.clear_session();
    }

    fn clear_session(&mut self) {
        self.cursors.clear();
        self.connection.take();
        self.info = SessionInfo::default();
        self.dictionary = objects::DictionaryAccess::default();
        self.object_cache.clear();
        self.statistics = statistics::Statistics::default();
        self.connection_generation = self.connection_generation.wrapping_add(1);
        self.login_user.clear();
        self.instance_name.clear();
        self.reset_connection_defines();
    }

    pub(super) fn abandon(&mut self) {
        self.cursors.clear();
        if self.info.pending_transaction
            && let Some(connection) = &self.connection
        {
            // Attempt rollback with the existing call timeout before driver logout.
            let _ = connection.rollback();
        }
        self.disconnect();
    }

    fn reset_connection_defines(&mut self) {
        self.defines.insert("_USER".into(), self.login_user.clone());
        self.defines
            .insert("_CONNECT_IDENTIFIER".into(), self.instance_name.clone());
    }

    fn transaction(&mut self, action: Transaction, emit: &impl Fn(Event)) -> Result<()> {
        let connection = self.connection()?;
        match action {
            Transaction::Commit => connection.commit()?,
            Transaction::Rollback => connection.rollback()?,
        }
        self.info.pending_transaction = false;
        self.cursors.clear();
        if self.info.read_only {
            self.connection()?
                .execute("SET TRANSACTION READ ONLY", &[])?;
        }
        emit(Event::Output(
            match action {
                Transaction::Commit => "Committed.",
                Transaction::Rollback => "Rolled back.",
            }
            .into(),
        ));
        Ok(())
    }

    fn set_dbms_output(&mut self, enabled: bool) -> Result<()> {
        connect::set_dbms_output(self.connection()?, enabled)?;
        self.info.dbms_output = enabled;
        if let Some(request) = &mut self.last_connection {
            request.dbms_output = enabled;
        }
        Ok(())
    }

    fn run_script(
        &mut self,
        run: ScriptRun<'_>,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
        ask: &impl Fn(&str, usize) -> Result<String>,
        ask_connection: &impl Fn(usize) -> Result<ConnectionReply>,
    ) {
        if run.allow_substitution {
            self.reset_connection_defines();
        }
        let mut statements = script::statements(run.source).peekable();
        if statements.peek().is_none() {
            emit(Event::Output("No statement to execute.".into()));
            return;
        }
        let generation = self.connection_generation;
        let before = run.statistics.then(|| {
            self.connection
                .as_ref()
                .ok_or(Error::Offline)
                .and_then(|connection| self.statistics.begin(connection, cancel))
        });
        for statement in statements {
            let line = run.start_line + statement.line - 1;
            let result = check_cancel(cancel).and_then(|()| {
                if !run.allow_substitution && statement.command != Command::Sql {
                    return Err(Error::Input(
                        "Object administration accepts Oracle SQL statements only.".into(),
                    ));
                }
                let source = statement.text(run.source);
                let expanded = if run.allow_substitution
                    && self.substitution.unwrap_or_default()
                    && !matches!(
                        statement.command,
                        Command::Remark | Command::Set | Command::Unsupported
                    ) {
                    script::substitute(source, &mut self.defines, |name, relative| {
                        ask(name, line + relative)
                    })?
                } else {
                    Cow::Borrowed(source)
                };
                check_cancel(cancel)?;
                if statement.command == Command::Connect
                    && script::significant_tokens(script::arguments(&expanded))
                        .all(|token| token == ";")
                {
                    self.check_script_reconnect()?;
                    let request = ask_connection(line)?;
                    return self.connect(request, cancel, emit);
                }
                self.run_statement(statement.command, &expanded, source, run.rows, cancel, emit)
            });
            if let Err(error) = result {
                let recoverable = matches!(error, Error::Database { .. } | Error::Input(_));
                self.report(error, Some(line), emit);
                if run.halt_on_error || !recoverable {
                    break;
                }
            }
        }
        if generation == self.connection_generation
            && check_cancel(cancel).is_ok()
            && let (Some(before), Some(connection)) = (before, &self.connection)
        {
            match before.and_then(|before| self.statistics.finish(connection, cancel, &before)) {
                Ok(grid) => emit(Event::Statistics(grid)),
                Err(Error::Cancelled) => {}
                Err(Error::Database {
                    code: 942 | 1031, ..
                }) => emit(Event::Output(
                    "Session statistics require access to V$MYSTAT and V$STATNAME.".into(),
                )),
                Err(Error::Lost) => self.report(Error::Lost, None, emit),
                Err(Error::Timeout) => emit(Event::Output("Session statistics timed out.".into())),
                Err(_) => emit(Event::Output(
                    "Could not read Oracle session statistics.".into(),
                )),
            }
        }
        emit(Event::Bindings(
            self.binds
                .iter()
                .map(|(name, bind)| (name.clone(), bind.clone()))
                .collect(),
        ));
    }

    fn run_statement(
        &mut self,
        command: Command,
        sql: &str,
        source: &str,
        rows: usize,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let arguments = script::arguments(sql);
        match command {
            Command::Sql => self.execute(sql, source, rows, cancel, emit),
            Command::Execute => {
                let block = procedure_block(arguments)?;
                self.execute(&block, source, rows, cancel, emit)
            }
            Command::Remark => Ok(()),
            Command::Prompt => {
                emit(Event::Output(arguments.into()));
                Ok(())
            }
            Command::Define => {
                if let Some((name, value)) = arguments.split_once('=') {
                    self.defines
                        .insert(script::bind_name(name.trim()), define_value(value.trim()));
                    self.substitution.get_or_insert(true);
                } else {
                    for (name, value) in &self.defines {
                        if arguments.is_empty() || name.eq_ignore_ascii_case(arguments) {
                            emit(Event::Output(format!("{name} = {value}")));
                        }
                    }
                }
                Ok(())
            }
            Command::Undefine => {
                for name in arguments.split_whitespace() {
                    self.defines.remove(&script::bind_name(name));
                }
                Ok(())
            }
            Command::Variable => {
                let arguments = bind_arguments(arguments);
                if let Some((name, specification)) = arguments.split_once(char::is_whitespace) {
                    let name = script::bind_name(name);
                    let bind = binds::declaration(specification.trim())?;
                    self.set_bind(name, bind);
                } else {
                    for (name, value) in &self.binds {
                        if arguments.is_empty() || name.eq_ignore_ascii_case(arguments) {
                            emit(Event::Output(format!("{name}  {:?}", value.kind)));
                        }
                    }
                }
                Ok(())
            }
            Command::Print => {
                let arguments = bind_arguments(arguments);
                if arguments.split_whitespace().count() != 1 {
                    return Err(Error::Input("PRINT accepts one bind variable name.".into()));
                }
                let name = script::bind_name(arguments);
                let bind = self
                    .binds
                    .get(&name)
                    .ok_or_else(|| Error::Input(format!("Bind {name} is undefined.")))?;
                if bind.kind == BindType::Cursor {
                    emit(Event::Output(format!("{name} = NULL")));
                } else {
                    emit(Event::Grid(binds::scalar_grid(name, bind)));
                }
                Ok(())
            }
            Command::Connect => {
                self.check_script_reconnect()?;
                let timeout = self
                    .last_connection
                    .as_ref()
                    .map_or(SESSION_TIMEOUT, |request| request.timeout);
                self.connect(
                    ConnectionReply {
                        credentials: script_credentials(arguments)?,
                        timeout,
                        dbms_output: false,
                    },
                    cancel,
                    emit,
                )
            }
            Command::Disconnect => {
                if self.info.pending_transaction {
                    return Err(Error::Input(
                        "Commit or roll back before disconnecting in a script.".into(),
                    ));
                }
                self.disconnect();
                Ok(())
            }
            Command::Set => {
                let setting = arguments
                    .split_whitespace()
                    .map(str::to_ascii_uppercase)
                    .collect::<Vec<_>>();
                match setting
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .as_slice()
                {
                    ["DEFINE", "ON"] => self.substitution = Some(true),
                    ["DEFINE", "OFF"] => self.substitution = Some(false),
                    ["SERVEROUTPUT", "ON", ..] => self.set_dbms_output(true)?,
                    ["SERVEROUTPUT", "OFF"] => self.set_dbms_output(false)?,
                    _ => emit_skipped(sql, emit),
                }
                Ok(())
            }
            Command::Show if arguments.eq_ignore_ascii_case("USER") => {
                emit(Event::Output(format!("USER is {}", self.info.schema)));
                Ok(())
            }
            Command::Show | Command::Describe | Command::Unsupported => {
                emit_skipped(sql, emit);
                Ok(())
            }
        }
    }

    fn check_script_reconnect(&self) -> Result<()> {
        if self.info.pending_transaction {
            return Err(Error::Input(
                "Commit or roll back before connecting to another database in a script.".into(),
            ));
        }
        Ok(())
    }

    fn execute(
        &mut self,
        sql: &str,
        source: &str,
        rows: usize,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let mut words = script::significant_tokens(sql);
        let command = words.next().unwrap_or_default();
        let argument = words.next().unwrap_or_default();
        let mut rest = words.peekable();
        let commit = command.eq_ignore_ascii_case("COMMIT");
        let rollback = command.eq_ignore_ascii_case("ROLLBACK");
        let bare_transaction =
            argument.is_empty() || argument.eq_ignore_ascii_case("WORK") && rest.peek().is_none();
        if bare_transaction && (commit || rollback) {
            let action = if commit {
                Transaction::Commit
            } else {
                Transaction::Rollback
            };
            return self.transaction(action, emit);
        }
        if self.info.read_only
            && !command.eq_ignore_ascii_case("SELECT")
            && !command.eq_ignore_ascii_case("WITH")
        {
            return Err(Error::Input("This session is in read-only mode.".into()));
        }
        let rollback_to = rollback
            && (argument.eq_ignore_ascii_case("TO")
                || argument.eq_ignore_ascii_case("WORK")
                    && rest
                        .next()
                        .is_some_and(|word| word.eq_ignore_ascii_case("TO")));
        let transaction_end = commit || rollback && !rollback_to;
        let alter_session =
            command.eq_ignore_ascii_case("ALTER") && argument.eq_ignore_ascii_case("SESSION");
        let session_control = alter_session
            || command.eq_ignore_ascii_case("ALTER") && argument.eq_ignore_ascii_case("SYSTEM")
            || command.eq_ignore_ascii_case("SET") && argument.eq_ignore_ascii_case("ROLE");
        let schema_change = alter_session
            && rest
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("SET"))
            && rest
                .next()
                .is_some_and(|word| word.eq_ignore_ascii_case("CURRENT_SCHEMA"));

        let started = Instant::now();
        let fetch_rows = query_batch_size(rows);
        let mut statement = self
            .connection()?
            .statement(sql)?
            .fetch_array_size(fetch_rows)
            .prefetch_rows(fetch_rows)
            .fetch_lobs()
            .build()?;
        let values = binds::bindings(statement.bind_names(), &self.binds)?;
        let refs: Vec<_> = values
            .iter()
            .map(|(name, value)| (name.as_str(), &**value))
            .collect();
        check_cancel(cancel)?;
        let summary = if statement.is_query() {
            if select_for_update(sql) {
                if self.info.read_only {
                    return Err(Error::Input(
                        "SELECT FOR UPDATE requires a read-write session.".into(),
                    ));
                }
                self.info.pending_transaction = true;
            }
            let cursor = statement.query_named(&refs)?;
            self.deliver_cursor("Query".into(), cursor, rows, cancel, emit, Some(source))?
        } else {
            // An interrupted DML/PLSQL call may still have changed the open transaction.
            if !session_control && !transaction_end && !rollback_to {
                self.info.pending_transaction = true;
            }
            if statement.is_ddl() || statement.is_plsql() || session_control {
                self.object_cache.clear();
            }
            let mut result = statement.execute_named(&refs)?;
            if session_control
                || command.eq_ignore_ascii_case("GRANT")
                || command.eq_ignore_ascii_case("REVOKE")
            {
                self.dictionary = objects::DictionaryAccess::default();
            }
            if transaction_end || statement.is_ddl() && !session_control {
                self.info.pending_transaction = false;
                self.cursors.clear();
            }
            let mut output = result.out_bind_data();
            let mut result_cursors = Vec::new();
            for index in 0..output.columns().len() {
                let column = &output.columns()[index];
                if column.db_type() == oracledb::DB_TYPE_CURSOR {
                    let name = column.name().to_owned();
                    if let Some(cursor) = output.take::<Option<Cursor>>(index)? {
                        result_cursors.push((name, cursor));
                    }
                } else {
                    let name = column.name().to_owned();
                    let bind = if self.binds.contains_key(&name) {
                        self.binds.get_mut(&name)
                    } else {
                        self.binds.get_mut(&script::bind_name(&name))
                    };
                    if let Some(bind) = bind {
                        let text = match decode(&mut output, index)? {
                            Cell::Null => None,
                            cell => Some(cell.text().into()),
                        };
                        if let Some(text) = text.as_deref()
                            && let Err(error) = binds::validate_length(&name, bind, text)
                        {
                            bind.text = None;
                            return Err(error);
                        }
                        bind.text = text;
                    }
                }
            }
            for (name, cursor) in result_cursors {
                self.deliver_cursor(name, cursor, rows, cancel, emit, None)?;
            }
            if schema_change {
                self.info.schema = self
                    .connection()?
                    .query_row(
                        "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM dual",
                        &[],
                    )?
                    .get(0)?;
            }
            if statement.is_dml() {
                format!("{} row(s) affected", result.rows_affected())
            } else {
                "Statement executed".into()
            }
        };
        let summary = format!("{summary} in {:.2}s", started.elapsed().as_secs_f64());
        emit(Event::Output(summary.clone()));
        if !script::tokens(sql).any(|token| {
            token.kind == TokenKind::Word && sql[token.bytes].eq_ignore_ascii_case("IDENTIFIED")
        }) {
            emit(Event::History {
                sql: source.into(),
                summary,
            });
        }
        if self.info.dbms_output {
            self.read_dbms_output(cancel, emit)?;
        }
        Ok(())
    }

    fn deliver_cursor(
        &mut self,
        title: String,
        cursor: Cursor,
        rows: usize,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
        query: Option<&str>,
    ) -> Result<String> {
        self.cursor_id = self.cursor_id.wrapping_add(1);
        let mut fetch = Fetch::new(self.cursor_id, title, cursor);
        let grid = fetch.page(rows, cancel)?;
        let summary = format!(
            "{} row(s) fetched{}",
            grid.rows.len(),
            if grid.more.is_some() {
                " (more available)"
            } else {
                ""
            }
        );
        if grid.more.is_some() {
            if self.cursors.len() == CURSORS {
                self.cursors.pop_front();
            }
            self.cursors.push_back(fetch);
        }
        emit(match query {
            Some(query) => Event::QueryResult {
                grid,
                query: query.to_owned(),
            },
            None => Event::Grid(grid),
        });
        Ok(summary)
    }

    fn read_dbms_output(&self, cancel: &AtomicBool, emit: &impl Fn(Event)) -> Result<()> {
        let connection = self.connection()?;
        let (sql, buffer) = dbms_output_batch();
        let mut binds: [&dyn ToDbValue; OUTPUT_BATCH + 1] = [buffer; OUTPUT_BATCH + 1];
        binds[0] = &oracledb::DB_TYPE_NUMBER;
        let mut lines = String::new();
        let result = (|| {
            loop {
                check_cancel(cancel)?;
                let mut execution = connection.execute(sql, &binds)?;
                let values = execution.out_bind_data();
                let count = values.get::<u32>(0)? as usize;
                if count > OUTPUT_BATCH {
                    return Err(Error::Driver(
                        "Oracle returned an invalid DBMS_OUTPUT line count.",
                    ));
                }
                for index in 1..=count {
                    let line = values.get::<Option<String>>(index)?.unwrap_or_default();
                    if lines.len() + line.len() + 1 > OUTPUT_EVENT_BYTES {
                        emit(Event::Output(std::mem::take(&mut lines)));
                    }
                    lines.push_str(&line);
                    lines.push('\n');
                }
                if count < OUTPUT_BATCH {
                    return Ok(());
                }
            }
        })();
        if !lines.is_empty() {
            emit(Event::Output(lines));
        }
        result
    }

    fn explain(&self, sql: &str, cancel: &AtomicBool, emit: &impl Fn(Event)) -> Result<()> {
        let connection = self.connection()?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let id = &id[..30];
        let explain =
            format!("EXPLAIN PLAN SET STATEMENT_ID = '{id}' INTO SYS.PLAN_TABLE$ FOR {sql}");
        let mut statement = connection.statement(&explain)?.build()?;
        let values = binds::bindings(statement.bind_names(), &self.binds)?;
        let refs: Vec<_> = values
            .iter()
            .map(|(name, value)| (name.as_str(), &**value))
            .collect();
        statement.execute_named(&refs)?;
        let result = (|| -> Result<()> {
            let text = objects::query_grid(
                connection,
                "Explain Plan",
                "SELECT plan_table_output FROM TABLE(SYS.DBMS_XPLAN.DISPLAY('SYS.PLAN_TABLE$', :1, 'TYPICAL'))",
                &[&id],
                cancel,
            )?;
            emit(Event::Plan(text));
            let (nodes, truncated) = read_plan_tree(connection, id, cancel)?;
            emit(Event::PlanTree { nodes, truncated });
            Ok(())
        })();
        let cleanup = connection.execute(
            "DELETE FROM SYS.PLAN_TABLE$ WHERE statement_id = :1",
            &[&id],
        );
        result?;
        cleanup?;
        Ok(())
    }

    fn extract_ddl(
        &mut self,
        objects: &[super::ObjectRef],
        options: Option<DdlOptions>,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        use objects::extraction;

        let connection = self.connection.as_ref().ok_or(Error::Offline)?;
        let selection_order = || ((0..objects.len()).collect::<Vec<_>>(), false);
        let (order, has_cycle) = if options.is_some_and(|options| options.order_dependencies)
            && objects.len() > 1
        {
            match extraction::order(connection, &mut self.dictionary, objects, cancel) {
                Ok(order) => order,
                Err(Error::Database {
                    code: 942 | 1031, ..
                }) => {
                    emit(Event::Output(
                        "Oracle did not allow dependency lookup. Keeping selection order.".into(),
                    ));
                    selection_order()
                }
                Err(error) => return Err(error),
            }
        } else {
            selection_order()
        };
        let mut skipped = 0;
        let mut missing_attachments = false;
        let mut text = String::new();
        for index in order {
            let object = &objects[index];
            check_cancel(cancel)?;
            let ddl = match objects::ddl(connection, object, cancel) {
                Ok(ddl) => ddl,
                Err(error) if objects.len() > 1 && matches!(error, Error::Database { .. }) => {
                    skipped += 1;
                    emit(Event::Output(format!(
                        "{} {}: {error}",
                        object.kind,
                        object.identifier()
                    )));
                    continue;
                }
                Err(error) => return Err(error),
            };
            let ddl = if options.is_some_and(|options| options.omit_local_index_partitions)
                && object.kind == "INDEX"
            {
                extraction::omit_local_partitions(&ddl)
            } else {
                Cow::Borrowed(ddl.as_str())
            };
            let mut extra = String::new();
            if let Some(options) = options {
                match extraction::append(
                    connection,
                    &mut self.dictionary,
                    object,
                    options,
                    &mut extra,
                    cancel,
                ) {
                    Ok(()) => {}
                    Err(Error::Database { .. }) => missing_attachments = true,
                    Err(error) => return Err(error),
                }
            }
            if text.len() + ddl.len() + extra.len() + 1 > 16 * 1024 * 1024 {
                return Err(Error::Input(
                    "DDL extraction exceeds the 16 MiB worksheet limit. Select fewer objects."
                        .into(),
                ));
            }
            text.push_str(&ddl);
            text.push_str(&extra);
            text.push('\n');
        }
        if !text.is_empty() {
            if has_cycle {
                emit(Event::Output(
                    "Detected cyclic Oracle dependencies. Review the DDL creation order.".into(),
                ));
            }
            let title = if let [object] = objects {
                object.name.clone()
            } else {
                "Schema DDL".into()
            };
            emit(Event::Ddl { title, text });
        }
        if missing_attachments {
            emit(Event::Output(
                "Oracle could not extract some comments or grants.".into(),
            ));
        }
        if skipped > 0 {
            emit(Event::Output(format!(
                "{skipped} object(s) could not be extracted."
            )));
        }
        Ok(())
    }
}

fn read_plan_tree(
    connection: &Connection,
    id: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<PlanNode>, bool)> {
    check_cancel(cancel)?;
    let limit = PLAN_NODES + 1;
    let rows = connection
        .statement(
            "SELECT * FROM (
               SELECT id, parent_id, CASE WHEN parent_id IS NOT NULL THEN position END,
                      operation, options, object_owner, object_name, object_type,
                      TO_CHAR(cost), TO_CHAR(cardinality), TO_CHAR(bytes),
                      TO_CHAR(cpu_cost), TO_CHAR(io_cost), TO_CHAR(temp_space),
                      access_predicates, filter_predicates
               FROM SYS.PLAN_TABLE$ WHERE statement_id = :1 ORDER BY id
             ) WHERE ROWNUM <= :2",
        )?
        .fetch_array_size(32)
        .build()?
        .query(&[&id, &limit])?;
    let mut nodes = Vec::new();
    for row in rows {
        check_cancel(cancel)?;
        let row = row?;
        if nodes.len() == PLAN_NODES as usize {
            return Ok((nodes, true));
        }
        nodes.push(PlanNode {
            id: row.get(0)?,
            parent_id: row.get(1)?,
            position: row.get(2)?,
            operation: row.get(3)?,
            options: row.get(4)?,
            object_owner: row.get(5)?,
            object_name: row.get(6)?,
            object_type: row.get(7)?,
            cost: row.get(8)?,
            cardinality: row.get(9)?,
            bytes: row.get(10)?,
            cpu_cost: row.get(11)?,
            io_cost: row.get(12)?,
            temp_space: row.get(13)?,
            access_predicates: row.get(14)?,
            filter_predicates: row.get(15)?,
        });
    }
    Ok((nodes, false))
}

struct ScriptRun<'a> {
    source: &'a str,
    rows: usize,
    start_line: usize,
    statistics: bool,
    halt_on_error: bool,
    allow_substitution: bool,
}

fn query_batch_size(page_rows: usize) -> u32 {
    // The grid reads one additional row to determine whether a next page exists.
    (page_rows.clamp(1, QUERY_FETCH_BATCH - 1) + 1) as u32
}

fn select_for_update(sql: &str) -> bool {
    let mut depth = 0usize;
    let mut previous_for = false;
    for token in script::significant_tokens(sql) {
        match token {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && previous_for && token.eq_ignore_ascii_case("UPDATE") {
            return true;
        }
        previous_for = depth == 0 && token.eq_ignore_ascii_case("FOR");
    }
    false
}

fn define_value(value: &str) -> String {
    let quoted = |quote| {
        value
            .strip_prefix(quote)
            .and_then(|text| text.strip_suffix(quote))
    };
    if let Some(inner) = quoted('"') {
        inner.replace("\"\"", "\"")
    } else if let Some(inner) = quoted('\'') {
        inner.replace("''", "'")
    } else {
        value.into()
    }
}

fn procedure_block(arguments: &str) -> Result<String> {
    let last = script::tokens(arguments)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .last()
        .ok_or_else(|| Error::Input("EXECUTE requires a PL/SQL statement.".into()))?;
    let terminator = if &arguments[last.bytes.clone()] == ";" {
        ""
    } else {
        ";"
    };
    Ok(format!(
        "BEGIN {}{terminator}\nEND;",
        &arguments[..last.bytes.end]
    ))
}

fn dbms_output_batch() -> &'static (String, String) {
    static BATCH: OnceLock<(String, String)> = OnceLock::new();
    BATCH.get_or_init(|| {
        let mut sql = format!(
            "DECLARE lines SYS.DBMS_OUTPUT.CHARARR; amount INTEGER := {OUTPUT_BATCH};\n\
            BEGIN SYS.DBMS_OUTPUT.GET_LINES(lines, amount); :1 := amount;\n"
        );
        for index in 1..=OUTPUT_BATCH {
            sql.push_str(&format!(
                ":{} := CASE WHEN amount >= {index} THEN lines({index}) END;\n",
                index + 1
            ));
        }
        sql.push_str("END;");
        // The driver infers the VARCHAR2 bind capacity from the initial string.
        // Subsequent cached executions already know these are OUT binds.
        (sql, " ".repeat(32767))
    })
}

fn script_credentials(arguments: &str) -> Result<Credentials> {
    let invalid = || {
        Error::Input("Use CONNECT username/password@address [AS SYSDBA|SYSOPER], or open the connection dialog.".into())
    };
    let (credentials, role) = if let Some((body, role)) = arguments.rsplit_once(' ') {
        match role.to_ascii_uppercase().as_str() {
            "SYSDBA" | "SYSOPER" => {
                let (body, operator) = body.trim_end().rsplit_once(' ').ok_or_else(invalid)?;
                if !operator.eq_ignore_ascii_case("AS") {
                    return Err(invalid());
                }
                (
                    body,
                    if role.eq_ignore_ascii_case("SYSDBA") {
                        Role::Sysdba
                    } else {
                        Role::Sysoper
                    },
                )
            }
            _ => (arguments, Role::Normal),
        }
    } else {
        (arguments, Role::Normal)
    };
    let (credentials, database) = credentials.rsplit_once('@').ok_or_else(invalid)?;
    let (username, password) = credentials.split_once('/').ok_or_else(invalid)?;
    if username.is_empty() || database.is_empty() {
        return Err(invalid());
    }
    Ok(Credentials {
        profile: Profile {
            username: username.trim_matches('"').into(),
            database: database.into(),
            target: Target::Tns,
            role,
            ..Profile::default()
        },
        password: Zeroizing::new(password.trim_matches('"').into()),
    })
}

fn bind_arguments(arguments: &str) -> &str {
    let end = script::tokens(arguments)
        .filter(|token| {
            !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment)
                && &arguments[token.bytes.clone()] != ";"
        })
        .last()
        .map_or(0, |token| token.bytes.end);
    &arguments[..end]
}

fn emit_skipped(source: &str, emit: &impl Fn(Event)) {
    if let Some(keyword) = script::significant_tokens(source).next() {
        emit(Event::Output(format!(
            "{} is unsupported. Skipped.",
            keyword.to_ascii_uppercase()
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_failure_keeps_the_last_login_until_explicit_disconnect() {
        let mut session = Session {
            last_connection: Some(ConnectionReply {
                credentials: Credentials {
                    profile: Profile::default(),
                    password: Zeroizing::default(),
                },
                timeout: SESSION_TIMEOUT,
                dbms_output: false,
            }),
            ..Session::default()
        };
        session.report(Error::Lost, None, &|_| {});
        assert!(session.info().can_reconnect);
        assert!(session.info().connection.is_none());
        assert_eq!(session.info().generation, 1);
        session.disconnect();
        assert!(!session.info().can_reconnect);
    }

    #[test]
    fn query_batch_reserves_lookahead_and_caps_rows() {
        assert_eq!(query_batch_size(0), 2);
        assert_eq!(query_batch_size(1), 2);
        assert_eq!(query_batch_size(26), 27);
        assert_eq!(query_batch_size(1_000), 256);
        assert_eq!(query_batch_size(usize::MAX), 256);
    }

    #[test]
    fn detects_locking_selects_without_matching_literals_and_comments() {
        assert!(select_for_update(
            "WITH q AS (SELECT id FROM t) SELECT * FROM q FOR /* comment */ UPDATE NOWAIT"
        ));
        assert!(!select_for_update(
            "SELECT 'for update', \"FOR\", \"UPDATE\" FROM SYS.DUAL -- FOR UPDATE"
        ));
        assert!(!select_for_update("SELECT id FROM t /* FOR UPDATE */"));
    }
}
