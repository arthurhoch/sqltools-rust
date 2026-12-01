use std::{
    collections::{BTreeMap, VecDeque},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use bigdecimal::BigDecimal;
use oracledb::{Connection, Cursor, OracleNumber, ToDbValue};
use zeroize::Zeroizing;

use crate::script::{self, Command, TokenKind};

use super::{
    Bind, BindType, Cell, Credentials, Error, Event, Profile, Result, Role, SessionInfo, Target,
    Task, Transaction, check_cancel,
    grid::{Fetch, decode},
    objects,
};

const CURSORS: usize = 8;
const SESSION_TIMEOUT: u64 = 30;

#[derive(Default)]
pub(super) struct Session {
    connection: Option<Connection>,
    info: SessionInfo,
    defines: BTreeMap<String, String>,
    substitute: bool,
    binds: BTreeMap<String, Bind>,
    cursors: VecDeque<Fetch>,
    cursor_id: u64,
    timeout: Duration,
}

impl Session {
    pub(super) fn info(&self) -> SessionInfo {
        let mut info = self.info.clone();
        info.cursors = self.cursors.iter().map(Fetch::id).collect();
        info
    }

    pub(super) fn set_bind(&mut self, name: String, value: Bind) {
        self.binds.insert(name, value);
    }

    fn connection(&self) -> Result<&Connection> {
        self.connection.as_ref().ok_or(Error::Offline)
    }

    pub(super) fn run(&mut self, task: Task, cancel: &AtomicBool, emit: &impl Fn(Event)) {
        if let Err(error) = self.dispatch(task, cancel, emit) {
            self.report(error, None, emit);
        }
    }

    fn report(&mut self, error: Error, line: Option<usize>, emit: &impl Fn(Event)) {
        if matches!(error, Error::Lost | Error::Timeout) {
            self.disconnect();
        }
        emit(Event::Error {
            line,
            message: error.to_string(),
        });
    }

    fn dispatch(&mut self, task: Task, cancel: &AtomicBool, emit: &impl Fn(Event)) -> Result<()> {
        check_cancel(cancel)?;
        match task {
            Task::Connect {
                credentials,
                timeout,
                dbms_output,
            } => {
                self.timeout = Duration::from_secs(timeout.clamp(1, 600));
                self.open(credentials, emit)?;
                if dbms_output {
                    self.set_dbms_output(true)?;
                }
            }
            Task::TestConnection {
                credentials,
                timeout,
            } => {
                let mut test = Self {
                    timeout: Duration::from_secs(timeout.clamp(1, 600)),
                    ..Self::default()
                };
                test.open(credentials, &|_| {})?;
                emit(Event::Output(format!(
                    "Connection test succeeded for {}.",
                    test.info.schema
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
            }
            Task::DbmsOutput(enabled) => self.set_dbms_output(enabled)?,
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
                    },
                    cancel,
                    emit,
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
            Task::Explain(sql) => {
                let plan = self.explain(&sql, cancel)?;
                emit(Event::Plan(plan));
            }
            Task::Objects {
                schema,
                filter,
                kind,
            } => {
                emit(Event::Objects(objects::list(
                    self.connection()?,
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
            Task::Describe(object) => emit(Event::Object(objects::describe(
                self.connection()?,
                object,
                cancel,
            )?)),
            Task::RecycleBin => emit(Event::Grid(objects::query_grid(
                self.connection()?,
                "Recycle Bin",
                "SELECT object_name, original_name, type, droptime, can_undrop, can_purge FROM user_recyclebin ORDER BY droptime DESC",
                &[],
                cancel,
            )?)),
            Task::Ddl(objects) => self.extract_ddl(&objects, cancel, emit)?,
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

    fn open(&mut self, credentials: Credentials, emit: &impl Fn(Event)) -> Result<()> {
        // This driver flag prints packets, including authentication, to stdout.
        if std::env::var_os("RSO_DEBUG_PACKETS").is_some() {
            return Err(Error::Input(
                "Remove RSO_DEBUG_PACKETS from the environment before connecting.".into(),
            ));
        }
        let Credentials { profile, password } = credentials;
        let timeout = if self.timeout.is_zero() {
            Duration::from_secs(SESSION_TIMEOUT)
        } else {
            self.timeout
        };
        let endpoint = endpoint(&profile, timeout)?;
        let mut config = oracledb::Config::default()
            .set_driver_name("SQLTools Rust")
            .set_credentials(profile.username.trim(), &password)
            .set_transport_connect_timeout(Some(timeout))
            .set_stmtcachesize(20)
            .set_auth_mode(match profile.role {
                Role::Normal => oracledb::AUTH_MODE_DEFAULT,
                Role::Sysdba => oracledb::AUTH_MODE_SYSDBA,
                Role::Sysoper => oracledb::AUTH_MODE_SYSOPER,
            });
        if !profile.tns_admin.trim().is_empty() {
            config = config.set_config_dir(profile.tns_admin.trim());
        }
        if !profile.wallet.trim().is_empty() {
            config = config.set_wallet_location(profile.wallet.trim());
        }
        let config = config.set_connect_string(&endpoint)?;
        let result = || -> Result<(Connection, String)> {
            let connection = oracledb::connect(config)?;
            connection.set_call_timeout(Some(timeout))?;
            connection.execute("ALTER SESSION SET NLS_NUMERIC_CHARACTERS='.,'", &[])?;
            let schema = connection
                .query_row(
                    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM dual",
                    &[],
                )?
                .get(0)?;
            if profile.read_only {
                connection.execute("SET TRANSACTION READ ONLY", &[])?;
            }
            Ok((connection, schema))
        };
        let (connection, schema) = result().map_err(|error| {
            if matches!(error, Error::Lost | Error::Timeout) {
                Error::Driver(
                    "Could not establish the connection. Check the host, port and network.",
                )
            } else {
                error
            }
        })?;
        self.disconnect();
        let name = if profile.name.trim().is_empty() {
            format!(
                "{}@{}",
                profile.username,
                if profile.target == Target::Tns && profile.database.starts_with('(') {
                    "Oracle"
                } else {
                    &profile.database
                }
            )
        } else {
            profile.name
        };
        self.connection = Some(connection);
        self.info = SessionInfo {
            connection: Some(name),
            schema,
            read_only: profile.read_only,
            ..Default::default()
        };
        emit(Event::Output(format!("Connected as {}.", self.info.schema)));
        Ok(())
    }

    fn disconnect(&mut self) {
        self.cursors.clear();
        self.connection.take();
        self.info = SessionInfo::default();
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
        self.connection()?.execute(
            if enabled {
                "BEGIN DBMS_OUTPUT.ENABLE(NULL); END;"
            } else {
                "BEGIN DBMS_OUTPUT.DISABLE; END;"
            },
            &[],
        )?;
        self.info.dbms_output = enabled;
        Ok(())
    }

    fn run_script(&mut self, run: ScriptRun<'_>, cancel: &AtomicBool, emit: &impl Fn(Event)) {
        let ScriptRun {
            source,
            rows,
            start_line,
            statistics,
            halt_on_error,
        } = run;
        let statements = script::split(source);
        if statements.is_empty() {
            emit(Event::Output("No statement to execute.".into()));
            return;
        }
        let before = if statistics {
            self.connection().and_then(session_stats).ok()
        } else {
            None
        };
        for statement in statements {
            let line = start_line + statement.line - 1;
            let result = check_cancel(cancel)
                .and_then(|()| self.run_statement(source, &statement, rows, cancel, emit));
            if let Err(error) = result {
                let recoverable = matches!(error, Error::Database { .. } | Error::Input(_));
                self.report(error, Some(line), emit);
                if halt_on_error || !recoverable {
                    break;
                }
            }
        }
        if statistics
            && !cancel.load(std::sync::atomic::Ordering::Relaxed)
            && let Ok(connection) = self.connection()
        {
            match before
                .and_then(|before| session_stats(connection).ok().map(|after| (before, after)))
            {
                Some((before, after)) => {
                    let rows = after
                        .into_iter()
                        .filter_map(|(name, end)| {
                            let change = end - before.get(&name).copied().unwrap_or_default();
                            (change != 0)
                                .then(|| vec![Cell::Text(name), Cell::Number(change.to_string())])
                        })
                        .collect();
                    let columns = vec![
                        super::Column {
                            name: "Statistic".into(),
                            data_type: "VARCHAR2".into(),
                        },
                        super::Column {
                            name: "Change".into(),
                            data_type: "NUMBER".into(),
                        },
                    ];
                    emit(Event::Statistics(super::Grid {
                        title: "Statistics".into(),
                        columns,
                        rows,
                        more: None,
                    }));
                }
                None => emit(Event::Output(
                    "Session statistics require access to V$MYSTAT and V$STATNAME.".into(),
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
        source: &str,
        statement: &script::Statement,
        rows: usize,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let arguments = statement.arguments(source);
        match statement.command {
            Command::Sql => self.execute(statement.text(source), rows, cancel, emit),
            Command::Execute => self.execute(
                &format!("BEGIN {}; END;", arguments.trim_end_matches(';')),
                rows,
                cancel,
                emit,
            ),
            Command::Remark => Ok(()),
            Command::Prompt => {
                emit(Event::Output(arguments.into()));
                Ok(())
            }
            Command::Define => {
                if let Some((name, value)) = arguments.split_once('=') {
                    self.defines.insert(
                        script::bind_name(name.trim()),
                        value.trim().trim_matches('"').into(),
                    );
                    self.substitute = true;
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
                if arguments.is_empty() {
                    for (name, value) in &self.binds {
                        emit(Event::Output(format!("{name}  {:?}", value.kind)));
                    }
                    return Ok(());
                }
                let mut parts = arguments.splitn(2, char::is_whitespace);
                let name = script::bind_name(parts.next().unwrap_or_default());
                let kind = parts
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .split('(')
                    .next()
                    .unwrap_or_default()
                    .trim();
                let kind = match kind.to_ascii_uppercase().as_str() {
                    "NUMBER" | "INTEGER" => BindType::Number,
                    "RAW" => BindType::Binary,
                    "REFCURSOR" => BindType::Cursor,
                    "CHAR" | "VARCHAR" | "VARCHAR2" | "NCHAR" | "NVARCHAR2" => BindType::Text,
                    _ => {
                        return Err(Error::Input(
                            "VARIABLE supports NUMBER, VARCHAR2, RAW and REFCURSOR.".into(),
                        ));
                    }
                };
                self.set_bind(name, Bind { kind, text: None });
                Ok(())
            }
            Command::Print => {
                let name = script::bind_name(arguments.trim());
                let bind = self
                    .binds
                    .get(&name)
                    .ok_or_else(|| Error::Input(format!("Bind {name} is undefined.")))?;
                emit(Event::Output(format!(
                    "{name} = {}",
                    bind.text.as_deref().unwrap_or("NULL")
                )));
                Ok(())
            }
            Command::Connect => {
                if self.info.pending_transaction {
                    return Err(Error::Input(
                        "Commit or roll back before connecting to another database in a script."
                            .into(),
                    ));
                }
                self.open(script_credentials(arguments)?, emit)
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
                    ["DEFINE", "ON"] => self.substitute = true,
                    ["DEFINE", "OFF"] => self.substitute = false,
                    ["SERVEROUTPUT", "ON", ..] => self.set_dbms_output(true)?,
                    ["SERVEROUTPUT", "OFF"] => self.set_dbms_output(false)?,
                    _ => return Err(Error::Input("SET supports DEFINE and SERVEROUTPUT.".into())),
                }
                Ok(())
            }
            Command::Show if arguments.eq_ignore_ascii_case("USER") => {
                emit(Event::Output(format!("USER is {}", self.info.schema)));
                Ok(())
            }
            Command::Show | Command::Describe => Err(Error::Input(
                "Use the Object Viewer for metadata and compilation errors.".into(),
            )),
        }
    }

    fn execute(
        &mut self,
        source: &str,
        rows: usize,
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let sql = if self.substitute {
            script::substitute(source, &self.defines).map_err(Error::Input)?
        } else {
            source.to_owned()
        };
        let command = sql
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_end_matches(';')
            .to_ascii_uppercase();
        if sql.trim().eq_ignore_ascii_case("COMMIT")
            || sql.trim().eq_ignore_ascii_case("COMMIT WORK")
        {
            return self.transaction(Transaction::Commit, emit);
        }
        if sql.trim().eq_ignore_ascii_case("ROLLBACK")
            || sql.trim().eq_ignore_ascii_case("ROLLBACK WORK")
        {
            return self.transaction(Transaction::Rollback, emit);
        }
        if self.info.read_only && !matches!(command.as_str(), "SELECT" | "WITH") {
            return Err(Error::Input("This session is in read-only mode.".into()));
        }

        let started = Instant::now();
        let mut statement = self
            .connection()?
            .statement(&sql)?
            .fetch_array_size(rows.clamp(1, 64) as u32)
            .prefetch_rows(1)
            .fetch_lobs()
            .build()?;
        let values = bindings(statement.bind_names(), &self.binds)?;
        let refs: Vec<_> = values
            .iter()
            .map(|(name, value)| (name.as_str(), &**value))
            .collect();
        check_cancel(cancel)?;
        let summary = if statement.is_query() {
            let cursor = statement.query_named(&refs)?;
            self.deliver_cursor("Query".into(), cursor, rows, cancel, emit)?
        } else {
            // An interrupted DML/PLSQL call may still have changed the open transaction.
            self.info.pending_transaction = true;
            let mut result = statement.execute_named(&refs)?;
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
                        bind.text = match decode(&mut output, index)? {
                            Cell::Null => None,
                            cell => Some(cell.text().into()),
                        };
                    }
                }
            }
            for (name, cursor) in result_cursors {
                self.deliver_cursor(name, cursor, rows, cancel, emit)?;
            }
            if statement.is_ddl() {
                self.info.pending_transaction = false;
            }
            if command == "ALTER" && sql.to_ascii_uppercase().contains("CURRENT_SCHEMA") {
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
        if !script::tokens(source).any(|token| {
            token.kind == TokenKind::Word && source[token.bytes].eq_ignore_ascii_case("IDENTIFIED")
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
        emit(Event::Grid(grid));
        Ok(summary)
    }

    fn read_dbms_output(&self, cancel: &AtomicBool, emit: &impl Fn(Event)) -> Result<()> {
        let connection = self.connection()?;
        let mut lines = String::new();
        for _ in 0..200 {
            check_cancel(cancel)?;
            let mut result = connection.execute(
                "BEGIN DBMS_OUTPUT.GET_LINE(:1, :2); END;",
                &[&oracledb::DB_TYPE_VARCHAR, &oracledb::DB_TYPE_NUMBER],
            )?;
            let values = result.out_bind_data();
            if values.get::<i32>(1)? != 0 {
                break;
            }
            if let Some(line) = values.get::<Option<String>>(0)? {
                lines.push_str(&line);
            }
            lines.push('\n');
            if lines.len() > 256 * 1024 {
                lines.push_str("DBMS_OUTPUT page limit reached.");
                break;
            }
        }
        if !lines.is_empty() {
            emit(Event::Output(lines));
        }
        Ok(())
    }

    fn explain(&self, sql: &str, cancel: &AtomicBool) -> Result<super::Grid> {
        let connection = self.connection()?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let id = &id[..30];
        let explain =
            format!("EXPLAIN PLAN SET STATEMENT_ID = '{id}' INTO SYS.PLAN_TABLE$ FOR {sql}");
        let mut statement = connection.statement(&explain)?.build()?;
        let values = bindings(statement.bind_names(), &self.binds)?;
        let refs: Vec<_> = values
            .iter()
            .map(|(name, value)| (name.as_str(), &**value))
            .collect();
        statement.execute_named(&refs)?;
        let result = objects::query_grid(
            connection,
            "Explain Plan",
            "SELECT plan_table_output FROM TABLE(SYS.DBMS_XPLAN.DISPLAY('SYS.PLAN_TABLE$', :1, 'TYPICAL'))",
            &[&id],
            cancel,
        );
        connection.execute(
            "DELETE FROM SYS.PLAN_TABLE$ WHERE statement_id = :1",
            &[&id],
        )?;
        result
    }

    fn extract_ddl(
        &self,
        objects: &[super::ObjectRef],
        cancel: &AtomicBool,
        emit: &impl Fn(Event),
    ) -> Result<()> {
        let mut skipped = 0;
        let mut text = String::new();
        for object in objects {
            check_cancel(cancel)?;
            match objects::ddl(self.connection()?, object, cancel) {
                Ok(ddl) if text.len() + ddl.len() <= 16 * 1024 * 1024 => {
                    text.push_str(&ddl);
                    text.push('\n');
                }
                Ok(_) => {
                    return Err(Error::Input(
                        "DDL extraction exceeds the 16 MiB worksheet limit. Select fewer objects."
                            .into(),
                    ));
                }
                Err(error) if objects.len() > 1 && matches!(error, Error::Database { .. }) => {
                    skipped += 1;
                    emit(Event::Output(format!(
                        "{} {}: {error}",
                        object.kind,
                        object.identifier()
                    )));
                }
                Err(error) => return Err(error),
            }
        }
        if !text.is_empty() {
            let title = if let [object] = objects {
                object.name.clone()
            } else {
                "Schema DDL".into()
            };
            emit(Event::Ddl { title, text });
        }
        if skipped > 0 {
            emit(Event::Output(format!(
                "{skipped} object(s) could not be extracted."
            )));
        }
        Ok(())
    }
}

struct ScriptRun<'a> {
    source: &'a str,
    rows: usize,
    start_line: usize,
    statistics: bool,
    halt_on_error: bool,
}

fn endpoint(profile: &Profile, timeout: Duration) -> Result<String> {
    let database = profile.database.trim();
    if database.is_empty() {
        return Err(Error::Input(
            "Enter an Oracle service name, SID or TNS alias.".into(),
        ));
    }
    if profile.target == Target::Tns {
        return Ok(database.into());
    }
    let host = profile.host.trim();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:[]".contains(&b))
        || !database
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-#$".contains(&b))
        || profile.port == 0
    {
        return Err(Error::Input(
            "Check the host, listener port and service name or SID.".into(),
        ));
    }
    let key = if profile.target == Target::Sid {
        "SID"
    } else {
        "SERVICE_NAME"
    };
    let protocol = if profile.tcps { "TCPS" } else { "TCP" };
    let seconds = timeout.as_secs();
    Ok(format!(
        "(DESCRIPTION=(CONNECT_TIMEOUT={seconds})(TRANSPORT_CONNECT_TIMEOUT={seconds})(RETRY_COUNT=0)(ADDRESS=(PROTOCOL={protocol})(HOST={host})(PORT={}))(CONNECT_DATA=({key}={database})))",
        profile.port
    ))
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

fn bindings(
    names: &[String],
    binds: &BTreeMap<String, Bind>,
) -> Result<Vec<(String, Box<dyn ToDbValue>)>> {
    names
        .iter()
        .map(|name| {
            let bind = binds
                .get(name.as_str())
                .or_else(|| binds.get(&script::bind_name(name)))
                .ok_or_else(|| {
                    Error::Input(format!(
                        "Set :{name} in Bind Variables or declare it with VARIABLE."
                    ))
                })?;
            let parse_error =
                || Error::Input(format!("Invalid {:?} value for :{name}.", bind.kind));
            let value: Box<dyn ToDbValue> = match (bind.kind, bind.text.as_deref()) {
                (BindType::Text, Some(text)) => Box::new(text.to_owned()),
                (BindType::Number, Some(number)) => {
                    Box::new(exact_number(number).ok_or_else(parse_error)?)
                }
                (BindType::Binary, Some(binary)) => {
                    Box::new(STANDARD.decode(binary).map_err(|_| parse_error())?)
                }
                (BindType::Text, None) => Box::new(oracledb::DB_TYPE_VARCHAR),
                (BindType::Number, None) => Box::new(oracledb::DB_TYPE_NUMBER),
                (BindType::Binary, None) => Box::new(oracledb::DB_TYPE_RAW),
                (BindType::Cursor, _) => Box::new(oracledb::DB_TYPE_CURSOR),
            };
            Ok((format!("\"{name}\""), value))
        })
        .collect()
}

fn exact_number(number: &str) -> Option<OracleNumber> {
    let number = number.trim();
    if number.len() > 512 {
        return None;
    }
    // Bound the exponent before normalizing or expanding decimal notation.
    if let Some((_, exponent)) = number.split_once(['e', 'E'])
        && exponent.parse::<i32>().ok()?.unsigned_abs() > 512
    {
        return None;
    }
    let decimal: BigDecimal = number.parse().ok()?;
    let decimal = decimal.normalized();
    let (coefficient, scale) = decimal.as_bigint_and_exponent();
    let digits = coefficient.to_string().trim_start_matches('-').len();
    let exponent = digits as i64 - scale - 1;
    if digits > 38 || !(-130..126).contains(&exponent) {
        return None;
    }
    decimal.to_plain_string().parse().ok()
}

fn session_stats(connection: &Connection) -> Result<BTreeMap<String, i64>> {
    connection.query(
        "SELECT s.name, m.value FROM v$mystat m JOIN v$statname s ON s.statistic# = m.statistic#",
        &[],
    )?.map(|row| {
        let row = row?;
        Ok((row.get(0)?, row.get(1)?))
    }).collect()
}
