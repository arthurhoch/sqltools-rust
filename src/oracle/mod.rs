pub(crate) mod diagram;
mod grid;
mod objects;
mod session;

use std::{
    io, mem,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

pub(crate) use grid::GridOutput;
pub(crate) use grid::LobOptions;
pub use grid::{
    Cell, Column, ExportOptions, FieldCase, Grid, GridArea, GridFileExport, GridFormat, GridView,
    LobPreview,
};
pub use objects::{
    DdlOptions, Identifier, OBJECT_TYPES, ObjectAdministration, ObjectDetails, ObjectName,
    ObjectRef, ObjectResolution, PackageArgument, PackageMember, ResolvedTarget,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Target {
    #[default]
    Service,
    Sid,
    Tns,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Role {
    #[default]
    Normal,
    Sysdba,
    Sysoper,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub username: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub target: Target,
    pub role: Role,
    pub tcps: bool,
    pub tns_admin: String,
    pub wallet: String,
    pub read_only: bool,
    pub autocommit: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            username: String::new(),
            host: "localhost".into(),
            port: 1521,
            database: "FREEPDB1".into(),
            target: Target::Service,
            role: Role::Normal,
            tcps: false,
            tns_admin: String::new(),
            wallet: String::new(),
            read_only: false,
            autocommit: false,
        }
    }
}

#[derive(Clone)]
pub struct Credentials {
    pub profile: Profile,
    pub password: Zeroizing<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BindType {
    #[default]
    Text,
    Number,
    Binary,
    Cursor,
    Char,
    Date,
    Clob,
    BinaryFloat,
    BinaryDouble,
}

#[derive(Clone, Default)]
pub struct Bind {
    pub kind: BindType,
    pub text: Option<String>,
    pub length: Option<usize>,
}

#[derive(Clone, Default)]
pub struct SessionInfo {
    pub connection: Option<String>,
    pub can_reconnect: bool,
    pub generation: u64,
    pub schema: String,
    pub read_only: bool,
    pub autocommit: bool,
    pub pending_transaction: bool,
    pub unconfirmed_write: bool,
    pub dbms_output: bool,
    pub substitution: bool,
    pub cursors: Vec<u64>,
}

pub enum Transaction {
    Commit,
    Rollback,
}

pub enum Task {
    Connect {
        credentials: Credentials,
        timeout: u64,
        connect_timeout: u64,
        dbms_output: bool,
    },
    Reconnect,
    TestConnection {
        credentials: Credentials,
        timeout: u64,
        connect_timeout: u64,
    },
    Disconnect,
    Ping,
    Transaction(Transaction),
    DbmsOutput(bool),
    ReadOnly(bool),
    SetSubstitution(bool),
    Run {
        source: String,
        start_line: usize,
        rows: usize,
        statistics: bool,
        halt_on_error: bool,
        progressive: bool,
        idle_probe_timeout_ms: u64,
    },
    Fetch {
        cursor: u64,
        rows: usize,
    },
    ReadLobPreviews(Vec<u64>),
    ReadLobValues(Vec<u64>),
    ExportGrid(Box<GridFileExport>),
    ExportGridForViewer(Box<GridFileExport>),
    Explain(String),
    Objects {
        schema: String,
        filter: String,
        kind: String,
    },
    Schemas,
    ResolveObject {
        name: ObjectName,
    },
    ObjectColumns {
        object: ObjectRef,
    },
    PrepareObjectAdministration {
        action: ObjectAdministration,
        objects: Vec<ObjectRef>,
    },
    RunObjectAdministration {
        source: String,
        rows: usize,
        statistics: bool,
    },
    Describe(ObjectRef),
    Ddl(Vec<ObjectRef>),
    DdlWithOptions {
        objects: Vec<ObjectRef>,
        options: DdlOptions,
    },
    TransformTable(ObjectRef),
    RecycleBin,
}

pub struct PlanNode {
    pub id: u32,
    pub parent_id: Option<u32>,
    pub position: Option<u32>,
    pub operation: String,
    pub options: Option<String>,
    pub object_owner: Option<String>,
    pub object_name: Option<String>,
    pub object_type: Option<String>,
    pub cost: Option<String>,
    pub cardinality: Option<String>,
    pub bytes: Option<String>,
    pub cpu_cost: Option<String>,
    pub io_cost: Option<String>,
    pub temp_space: Option<String>,
    pub access_predicates: Option<String>,
    pub filter_predicates: Option<String>,
}

pub enum Event {
    ExportProgress {
        written: usize,
        total: usize,
    },
    ExportSaved(std::path::PathBuf),
    ExportReadyToOpen(std::path::PathBuf),
    Status(SessionInfo),
    RestoringConnection,
    Grid(Grid),
    LobPreviews(Vec<(u64, Cell)>),
    QueryResult {
        grid: Grid,
        query: String,
        filling: bool,
    },
    QueryPage {
        cursor: u64,
        grid: Grid,
    },
    Plan(Grid),
    PlanTree {
        nodes: Vec<PlanNode>,
        truncated: bool,
    },
    Statistics(Grid),
    Output(String),
    Error {
        line: Option<usize>,
        message: String,
    },
    History {
        sql: String,
        summary: String,
    },
    Bindings(Vec<(String, Bind)>),
    Substitution {
        variable: String,
        line: usize,
    },
    ConnectionPrompt {
        line: usize,
    },
    Objects(Vec<ObjectRef>),
    Schemas(Vec<String>),
    ResolvedObject {
        name: ObjectName,
        resolution: Option<ObjectResolution>,
    },
    ObjectColumns {
        object: ObjectRef,
        columns: Vec<String>,
    },
    Object(ObjectDetails),
    Ddl {
        title: String,
        text: String,
    },
    Finished,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("Could not write the export. {0}")]
    ExportIo(#[from] io::Error),
    #[error("{0}")]
    Input(String),
    #[error("Use SET AUTOCOMMIT ON or OFF. The script was stopped before the next statement.")]
    InvalidAutocommit,
    #[error("Connect to Oracle to run this command.")]
    Offline,
    #[error("Cancellation requested. Check the session before resuming the script.")]
    Cancelled,
    #[error("Oracle call timed out. The outcome of a submitted operation may be unknown.")]
    Timeout,
    #[error("Opening the Oracle session exceeded its connection deadline.")]
    ConnectDeadline,
    #[error("{0} Check the outcome of the previous write in Oracle before submitting it again.")]
    UnconfirmedWrite(Box<Error>),
    #[error("The Oracle session was lost. The outcome of a submitted operation may be unknown.")]
    Lost,
    #[error("ORA-{code:05}: {message}")]
    Database { code: usize, message: String },
    #[error("{0}")]
    Driver(&'static str),
}

impl Error {
    fn after_write(error: oracledb::Error) -> Self {
        let cause = Self::from(error);
        if matches!(cause, Self::Timeout | Self::Lost) {
            Self::UnconfirmedWrite(Box::new(cause))
        } else {
            cause
        }
    }
}

impl From<oracledb::Error> for Error {
    fn from(error: oracledb::Error) -> Self {
        use oracledb::ErrorKind::*;
        match error.kind() {
            DbError(error) => {
                let code = error.code();
                match code {
                    1013 => Self::Cancelled,
                    28 | 1012 | 3113 | 3114 | 3135 => Self::Lost,
                    _ => {
                        let message = error.message().trim().chars().take(1_000).collect();
                        Self::Database { code, message }
                    }
                }
            }
            CallTimeoutExceeded => Self::Timeout,
            DeadConnection | NotConnected | UnableToRecover | StreamOperation => Self::Lost,
            InvalidSid(..) => Self::Driver("The listener does not recognize that SID."),
            InvalidServiceName(..) => {
                Self::Driver("The listener does not recognize that service name.")
            }
            ListenerRefusedConnection(..) => {
                Self::Driver("The Oracle listener refused the connection.")
            }
            InvalidConnectString(..)
            | TnsAliasNotFound(..)
            | NoConfigDir
            | InvalidNetworkName(..) => {
                Self::Driver("Check the connection address and TNS configuration.")
            }
            ServerVersionNotSupported => {
                Self::Driver("This Oracle version is unsupported by the thin driver.")
            }
            TlsOperation
            | PemFileOperation
            | WalletUnreadable(..)
            | WalletPasswordMissingOrInvalid(..) => {
                Self::Driver("Check the Oracle TLS certificates and wallet configuration.")
            }
            InvalidColumnIndex(..) | InvalidColumnName(..) => {
                Self::Driver("The Oracle driver did not return the expected result column.")
            }
            UnsupportedConversion(..) | UnsupportedDbType(..) => {
                Self::Driver("The result contains a type the Oracle thin driver cannot convert.")
            }
            InvalidBindName(..)
            | MissingBindValue(..)
            | WrongNumPositionalBinds(..)
            | DifferentTypes(..) => Self::Driver("The Oracle driver rejected the bind parameters."),
            NoDataFound => Self::Driver("The Oracle driver returned no data."),
            OutOfData | UnexpectedResult | UnknownTtcMessageType(..) => {
                Self::Driver("The Oracle driver could not read the server response.")
            }
            _ => Self::Driver("The Oracle driver could not complete the requested operation."),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

enum Request {
    Task(Box<Task>, u64, LobOptions, bool),
    SetBinds(Vec<(String, Bind)>),
}

#[derive(Clone)]
pub(crate) struct ConnectionReply {
    pub(crate) credentials: Credentials,
    pub(crate) timeout: u64,
    pub(crate) connect_timeout: u64,
    pub(crate) dbms_output: bool,
}

type PendingReply<T> = Mutex<Option<SyncSender<T>>>;
type SavedLogin = Arc<Mutex<Option<ConnectionReply>>>;

pub struct Worker {
    requests: SyncSender<Request>,
    pub events: Receiver<(u64, Event)>,
    cancel: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    substitution: Arc<PendingReply<String>>,
    connection_prompt: Arc<PendingReply<ConnectionReply>>,
    abandoned: Arc<AtomicBool>,
    last_login: SavedLogin,
    thread: Option<JoinHandle<()>>,
    retiring: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        Self::start_session(wake, None, Vec::new(), false)
    }

    fn start_session(
        wake: impl Fn() + Send + 'static,
        login: Option<ConnectionReply>,
        binds: Vec<(String, Bind)>,
        substitution_enabled: bool,
    ) -> io::Result<Self> {
        let (requests, receive) = mpsc::sync_channel(8);
        let (send, events) = mpsc::sync_channel(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancel);
        let active = Arc::new(AtomicBool::new(false));
        let in_flight = Arc::clone(&active);
        let substitution = Arc::new(Mutex::new(None));
        let pending_input = Arc::clone(&substitution);
        let connection_prompt = Arc::new(Mutex::new(None));
        let pending_connection = Arc::clone(&connection_prompt);
        let abandoned = Arc::new(AtomicBool::new(false));
        let retire = Arc::clone(&abandoned);
        let last_login = Arc::new(Mutex::new(login));
        let session_login = Arc::clone(&last_login);

        let thread = thread::Builder::new()
            .name("sqltools-oracle".into())
            .spawn(move || {
                let mut session =
                    session::Session::start(session_login, binds, substitution_enabled);
                loop {
                    let request = if session.reclaim_lobs() {
                        match receive.recv_timeout(std::time::Duration::from_secs(1)) {
                            Ok(request) => request,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else if let Ok(request) = receive.recv() {
                        request
                    } else {
                        break;
                    };
                    if retire.load(Ordering::Acquire) {
                        break;
                    }
                    match request {
                        Request::SetBinds(binds) => {
                            for (name, value) in binds {
                                session.set_bind(name, value);
                            }
                        }
                        Request::Task(task, id, lob_options, failed_history) => {
                            session.failed_history = failed_history;
                            session.set_lob_options(lob_options);
                            let emit = |event| {
                                if !retire.load(Ordering::Acquire) && send.send((id, event)).is_ok()
                                {
                                    wake();
                                }
                            };
                            let ask = |variable: &str, line| {
                                wait_for_reply(&pending_input, &token, || {
                                    emit(Event::Substitution {
                                        variable: variable.into(),
                                        line,
                                    });
                                })
                            };
                            let ask_connection = |line| {
                                wait_for_reply(&pending_connection, &token, || {
                                    emit(Event::ConnectionPrompt { line });
                                })
                            };
                            session.run(*task, &token, &emit, &ask, &ask_connection);
                            emit(Event::Status(session.info()));
                            in_flight.store(false, Ordering::Release);
                            emit(Event::Finished);
                        }
                    }
                }
                if retire.load(Ordering::Acquire) {
                    session.abandon();
                }
            })?;
        Ok(Self {
            requests,
            events,
            cancel,
            active,
            substitution,
            connection_prompt,
            abandoned,
            last_login,
            thread: Some(thread),
            retiring: None,
        })
    }

    pub fn submit(&self, task: Task, id: u64) -> bool {
        self.submit_with_options(task, id, LobOptions::default(), false)
    }

    pub(crate) fn submit_with_options(
        &self,
        task: Task,
        id: u64,
        options: LobOptions,
        failed_history: bool,
    ) -> bool {
        if self
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        self.cancel.store(false, Ordering::Relaxed);
        if self
            .requests
            .try_send(Request::Task(Box::new(task), id, options, failed_history))
            .is_ok()
        {
            return true;
        }
        self.active.store(false, Ordering::Release);
        false
    }

    pub fn set_bind(&self, name: String, bind: Bind) -> bool {
        self.set_binds(vec![(name, bind)])
    }

    pub(crate) fn set_binds(&self, binds: Vec<(String, Bind)>) -> bool {
        // One queue entry keeps a full batch together even when the worker is busy.
        self.requests.try_send(Request::SetBinds(binds)).is_ok()
    }

    pub fn provide_substitution(&self, value: String) -> bool {
        send_reply(&self.substitution, value)
    }

    pub fn provide_connection(
        &self,
        credentials: Credentials,
        timeout: u64,
        connect_timeout: u64,
        dbms_output: bool,
    ) -> bool {
        send_reply(
            &self.connection_prompt,
            ConnectionReply {
                credentials,
                timeout,
                connect_timeout,
                dbms_output,
            },
        )
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Ok(mut pending) = self.substitution.lock() {
            pending.take();
        }
        if let Ok(mut pending) = self.connection_prompt.lock() {
            pending.take();
        }
    }

    /// Retire this session and replace its event stream with an offline worker.
    /// The previous Oracle call can remain active until its driver call returns.
    fn ensure_retirement_slot(&self) -> io::Result<()> {
        if self
            .retiring
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The previous Oracle session is still closing.",
            ));
        }
        Ok(())
    }

    fn replace(&mut self, replacement: Self) {
        let mut retired = mem::replace(self, replacement);
        retired.abandoned.store(true, Ordering::Release);
        retired.cancel();
        self.retiring = retired.thread.take();
    }

    pub fn abandon(&mut self, wake: impl Fn() + Send + 'static) -> io::Result<()> {
        self.ensure_retirement_slot()?;
        self.replace(Self::start(wake)?);
        Ok(())
    }

    pub(crate) fn reconnect_busy(
        &mut self,
        id: u64,
        updated_login: Option<ConnectionReply>,
        binds: Vec<(String, Bind)>,
        substitution: bool,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<()> {
        self.ensure_retirement_slot()?;
        let login = match updated_login {
            Some(login) => login,
            None => self
                .last_login
                .lock()
                .map_err(|_| io::Error::other("The Oracle login is unavailable."))?
                .clone()
                .ok_or_else(|| {
                    io::Error::other("Connect to Oracle before starting a new session.")
                })?,
        };
        let replacement = Self::start_session(wake, Some(login), binds, substitution)?;
        if !replacement.submit(Task::Reconnect, id) {
            return Err(io::Error::other("The new Oracle worker is unavailable."));
        }
        self.replace(replacement);
        Ok(())
    }
}

fn wait_for_reply<T>(
    pending: &PendingReply<T>,
    cancel: &AtomicBool,
    announce: impl FnOnce(),
) -> Result<T> {
    let (reply, input) = mpsc::sync_channel(1);
    {
        let mut pending = pending
            .lock()
            .map_err(|_| Error::Driver("Worksheet input is unavailable."))?;
        check_cancel(cancel)?;
        pending.replace(reply);
    }
    announce();
    let value = input.recv().map_err(|_| Error::Cancelled)?;
    check_cancel(cancel)?;
    Ok(value)
}

fn send_reply<T>(pending: &PendingReply<T>, value: T) -> bool {
    pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.take())
        .is_some_and(|reply| reply.try_send(value).is_ok())
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

pub fn qualified_name(owner: &str, name: &str) -> String {
    format!("{}.{}", quote_identifier(owner), quote_identifier(name))
}

pub(crate) fn quote_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        net::{Ipv4Addr, TcpListener, TcpStream},
        sync::{Mutex, mpsc},
        thread,
        time::{Duration, Instant},
    };
    use zeroize::Zeroizing;

    use super::{ConnectionReply, Credentials, Error, Event, Profile, Task, Worker};

    #[test]
    fn abandon_replaces_event_stream_and_bounds_retiring_workers()
    -> Result<(), Box<dyn std::error::Error>> {
        let (blocked, started) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::sync_channel(1);
        let mut worker = Worker::start(move || {
            if blocked.try_send(()).is_ok() {
                let _ = resume.recv();
            }
        })?;
        let prompt = |source: &str| Task::Run {
            source: source.into(),
            start_line: 1,
            rows: 1,
            statistics: false,
            halt_on_error: true,
            progressive: false,
            idle_probe_timeout_ms: 750,
        };
        let wait = Duration::from_secs(5);
        assert!(worker.submit(prompt("PROMPT Old worksheet"), 1));
        started.recv_timeout(wait)?;

        worker.abandon(|| {})?;
        assert_eq!(
            worker.abandon(|| {}).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(worker.submit(prompt("PROMPT New worksheet"), 1));
        let (id, event) = worker.events.recv_timeout(wait)?;
        assert_eq!(id, 1);
        assert!(matches!(event, Event::Output(ref text) if text == "New worksheet"));
        let mut offline = false;
        loop {
            let (id, event) = worker.events.recv_timeout(wait)?;
            assert_eq!(id, 1);
            match event {
                Event::Status(info) => {
                    offline = info.connection.is_none() && info.cursors.is_empty()
                }
                Event::Bindings(_) => {}
                Event::Finished => break,
                _ => panic!("Replacement worker emitted an unexpected event"),
            }
        }
        assert!(offline);

        release.send(())?;
        let deadline = Instant::now() + wait;
        while worker
            .retiring
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            assert!(Instant::now() < deadline, "Retired worker did not exit");
            thread::sleep(Duration::from_millis(5));
        }
        worker.abandon(|| {})?;
        Ok(())
    }

    // These tests deliberately occupy the same process-wide login permits.
    static LOGIN_TESTS: Mutex<()> = Mutex::new(());

    fn silent_listener() -> io::Result<(TcpListener, Credentials)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let credentials = Credentials {
            profile: Profile {
                username: "DISPOSABLE_TEST".into(),
                host: Ipv4Addr::LOCALHOST.to_string(),
                port: listener.local_addr()?.port(),
                ..Default::default()
            },
            password: Zeroizing::new("fixture-only".into()),
        };
        Ok((listener, credentials))
    }

    fn accept_handshake(listener: &TcpListener, wait: Duration) -> io::Result<TcpStream> {
        let deadline = Instant::now() + wait;
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false)?;
                    return Ok(socket);
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[test]
    fn silent_logins_close_their_sockets_and_allow_a_fourth_connection()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Read;
        let _serial = LOGIN_TESTS.lock().unwrap();
        let (listener, credentials) = silent_listener()?;
        let worker = Worker::start(|| {})?;
        let wait = Duration::from_secs(5);
        // Repeat explicit cancellation to exercise socket replacement after timeouts.
        for attempt in 1..=8 {
            let cancel_login = attempt > 3;
            assert!(worker.submit(
                Task::TestConnection {
                    credentials: credentials.clone(),
                    timeout: 30,
                    connect_timeout: if cancel_login { 30 } else { 2 },
                },
                attempt
            ));
            let mut socket = accept_handshake(&listener, wait)
                .map_err(|error| format!("Login {attempt} did not open a socket: {error}"))?;
            socket.set_read_timeout(Some(wait))?;
            let expected = if cancel_login {
                // TCP accept can precede the driver's socket registration.
                // Wait for the Oracle handshake so cancellation exercises pending input.
                let mut handshake_byte = [0_u8; 1];
                socket.read_exact(&mut handshake_byte).map_err(|error| {
                    format!("Login {attempt} did not begin its Oracle handshake: {error}")
                })?;
                worker.cancel();
                Error::Cancelled
            } else {
                Error::ConnectDeadline
            };
            assert!(matches!(worker.events.recv_timeout(wait)?.1,
                Event::Error { message, .. } if message == expected.to_string()));
            assert!(matches!(
                worker.events.recv_timeout(wait)?.1,
                Event::Status(_)
            ));
            assert!(matches!(
                worker.events.recv_timeout(wait)?.1,
                Event::Finished
            ));
            // Drain the client's handshake. EOF (or reset) must come from the client.
            match socket.read_to_end(&mut Vec::new()) {
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => (),
                Err(error) => {
                    return Err(format!("Login {attempt} did not close its socket: {error}").into());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn busy_reconnect_opens_a_new_socket_before_the_old_handshake_returns()
    -> Result<(), Box<dyn std::error::Error>> {
        let _serial = LOGIN_TESTS.lock().unwrap();
        for use_edited_profile in [false, true] {
            let (old_listener, old_credentials) = silent_listener()?;
            let (new_listener, last_credentials) = silent_listener()?;
            let edited = ConnectionReply {
                credentials: last_credentials.clone(),
                timeout: 20,
                connect_timeout: 1,
                dbms_output: false,
            };
            let mut worker = Worker::start_session(
                || {},
                Some(ConnectionReply {
                    credentials: if use_edited_profile {
                        old_credentials.clone()
                    } else {
                        last_credentials
                    },
                    timeout: 20,
                    connect_timeout: 1,
                    dbms_output: false,
                }),
                Vec::new(),
                false,
            )?;
            assert!(worker.submit(
                Task::TestConnection {
                    credentials: old_credentials,
                    timeout: 20,
                    connect_timeout: 20,
                },
                1
            ));
            let wait = Duration::from_secs(5);
            let _old_socket = accept_handshake(&old_listener, wait)?;
            worker.reconnect_busy(
                2,
                use_edited_profile.then_some(edited),
                Vec::new(),
                true,
                || {},
            )?;
            let _new_socket = accept_handshake(&new_listener, wait)?;
            assert!(
                matches!(worker.events.recv_timeout(wait)?, (2, Event::Error { message, .. }) if message == Error::ConnectDeadline.to_string())
            );
            assert!(
                matches!(worker.events.recv_timeout(wait)?, (2, Event::Status(status)) if status.can_reconnect && status.substitution)
            );
            assert!(matches!(
                worker.events.recv_timeout(wait)?,
                (2, Event::Finished)
            ));
        }
        Ok(())
    }
}
