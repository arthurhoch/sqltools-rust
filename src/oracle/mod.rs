mod grid;
mod objects;
mod session;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

pub use grid::{Cell, Column, Grid, GridArea, GridFormat, GridView};
pub use objects::{OBJECT_TYPES, ObjectDetails, ObjectRef, PackageArgument, PackageMember};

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
}

#[derive(Clone, Default)]
pub struct Bind {
    pub kind: BindType,
    pub text: Option<String>,
}

#[derive(Clone, Default)]
pub struct SessionInfo {
    pub connection: Option<String>,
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
    Describe(ObjectRef),
    Ddl(Vec<ObjectRef>),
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
    Objects(Vec<ObjectRef>),
    Schemas(Vec<String>),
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
                if matches!(code, 28 | 1012 | 3113 | 3114 | 3135) {
                    Self::Lost
                } else {
                    let message = error.message().trim().chars().take(1_000).collect();
                    Self::Database { code, message }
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

pub struct Worker {
    requests: SyncSender<Request>,
    pub events: Receiver<(u64, Event)>,
    cancel: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    substitution: Arc<Mutex<Option<SyncSender<String>>>>,
}

impl Worker {
    pub fn start(wake: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let (requests, receive) = mpsc::sync_channel(8);
        let (send, events) = mpsc::sync_channel(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancel);
        let active = Arc::new(AtomicBool::new(false));
        let in_flight = Arc::clone(&active);
        let substitution = Arc::new(Mutex::new(None));
        let pending_input = Arc::clone(&substitution);

        thread::Builder::new()
            .name("sqltools-oracle".into())
            .spawn(move || {
                let mut session = session::Session::default();
                while let Ok(request) = receive.recv() {
                    match request {
                        Request::SetBind(name, value) => session.set_bind(name, value),
                        Request::Task(task, id) => {
                            let emit = |event| {
                                if send.send((id, event)).is_ok() {
                                    wake();
                                }
                            };
                            let ask = |variable: &str, line| {
                                let (reply, input) = mpsc::sync_channel(1);
                                {
                                    let mut pending = pending_input.lock().map_err(|_| {
                                        Error::Driver("Substitution input is unavailable.")
                                    })?;
                                    check_cancel(&token)?;
                                    pending.replace(reply);
                                }
                                emit(Event::Substitution {
                                    variable: variable.into(),
                                    line,
                                });
                                let value = input.recv().map_err(|_| Error::Cancelled)?;
                                check_cancel(&token)?;
                                Ok(value)
                            };
                            session.run(task, &token, &emit, &ask);
                            emit(Event::Status(session.info()));
                            in_flight.store(false, Ordering::Release);
                            emit(Event::Finished);
                        }
                    }
                }
            })?;
        Ok(Self {
            requests,
            events,
            cancel,
            active,
            substitution,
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
        let reply = self
            .substitution
            .lock()
            .ok()
            .and_then(|mut pending| pending.take());
        reply.is_some_and(|reply| reply.try_send(value).is_ok())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Ok(mut pending) = self.substitution.lock() {
            pending.take();
        }
    }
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
