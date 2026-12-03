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
pub use grid::{Cell, Column, Grid, GridArea, GridFormat, GridView};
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

#[derive(Clone, Deserialize, Serialize)]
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
        }
    }
}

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
    pub pending_transaction: bool,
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
        dbms_output: bool,
    },
    Reconnect,
    TestConnection {
        credentials: Credentials,
        timeout: u64,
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
    },
    Fetch {
        cursor: u64,
        rows: usize,
    },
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
    Status(SessionInfo),
    Grid(Grid),
    QueryResult {
        grid: Grid,
        query: String,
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
    #[error("{0}")]
    Input(String),
    #[error("Connect to Oracle to run this command.")]
    Offline,
    #[error("Cancellation requested. Check the session before resuming the script.")]
    Cancelled,
    #[error("Oracle call timed out. The outcome of a submitted operation may be unknown.")]
    Timeout,
    #[error("The Oracle session was lost. The outcome of a submitted operation may be unknown.")]
    Lost,
    #[error("ORA-{code:05}: {message}")]
    Database { code: usize, message: String },
    #[error("{0}")]
    Driver(&'static str),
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
    Task(Task, u64),
    SetBind(String, Bind),
}

struct ConnectionReply {
    credentials: Credentials,
    timeout: u64,
    dbms_output: bool,
}

type PendingReply<T> = Mutex<Option<SyncSender<T>>>;

pub struct Worker {
    requests: SyncSender<Request>,
    pub events: Receiver<(u64, Event)>,
    cancel: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    substitution: Arc<PendingReply<String>>,
    connection_prompt: Arc<PendingReply<ConnectionReply>>,
    abandoned: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    retiring: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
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

        let thread = thread::Builder::new()
            .name("sqltools-oracle".into())
            .spawn(move || {
                let mut session = session::Session::default();
                while let Ok(request) = receive.recv() {
                    if retire.load(Ordering::Acquire) {
                        break;
                    }
                    match request {
                        Request::SetBind(name, value) => session.set_bind(name, value),
                        Request::Task(task, id) => {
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
                            session.run(task, &token, &emit, &ask, &ask_connection);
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
            thread: Some(thread),
            retiring: None,
        })
    }

    pub fn submit(&self, task: Task, id: u64) -> bool {
        if self
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        self.cancel.store(false, Ordering::Relaxed);
        if self.requests.try_send(Request::Task(task, id)).is_ok() {
            return true;
        }
        self.active.store(false, Ordering::Release);
        false
    }

    pub fn set_bind(&self, name: String, bind: Bind) -> bool {
        self.requests.try_send(Request::SetBind(name, bind)).is_ok()
    }

    pub fn provide_substitution(&self, value: String) -> bool {
        send_reply(&self.substitution, value)
    }

    pub fn provide_connection(
        &self,
        credentials: Credentials,
        timeout: u64,
        dbms_output: bool,
    ) -> bool {
        send_reply(
            &self.connection_prompt,
            ConnectionReply {
                credentials,
                timeout,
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
    pub fn abandon(&mut self, wake: impl Fn() + Send + 'static) -> io::Result<()> {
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
        let replacement = Self::start(wake)?;
        let mut retired = mem::replace(self, replacement);
        retired.abandoned.store(true, Ordering::Release);
        retired.cancel();
        self.retiring = retired.thread.take();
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
        net::{Ipv4Addr, TcpListener},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use zeroize::Zeroizing;

    use super::{Credentials, Event, Profile, Task, Worker};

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

    #[test]
    fn abandon_releases_the_application_when_a_listener_holds_the_handshake()
    -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let mut worker = Worker::start(|| {})?;
        assert!(worker.submit(
            Task::Connect {
                credentials: Credentials {
                    profile: Profile {
                        username: "DISPOSABLE_TEST".into(),
                        host: Ipv4Addr::LOCALHOST.to_string(),
                        port: listener.local_addr()?.port(),
                        ..Default::default()
                    },
                    password: Zeroizing::new("fixture-only".into()),
                },
                timeout: 1,
                dbms_output: false,
            },
            1
        ));
        let wait = Duration::from_secs(5);
        let deadline = Instant::now() + wait;
        let socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error.into()),
            }
        };
        assert!(matches!(
            worker.events.recv_timeout(Duration::from_millis(1_100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        worker.abandon(|| {})?;
        assert!(worker.submit(Task::Disconnect, 1));
        assert!(
            matches!(worker.events.recv_timeout(wait)?.1, Event::Output(ref text) if text == "Disconnected.")
        );
        assert_eq!(
            worker.abandon(|| {}).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(socket);
        Ok(())
    }
}
