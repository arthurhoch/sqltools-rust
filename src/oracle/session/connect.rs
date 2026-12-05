use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use oracledb::Connection;

use crate::oracle::{
    ConnectionReply, Credentials, Error, Profile, Result, Role, SessionInfo, Target, check_cancel,
};

pub(super) struct Candidate {
    pub connection: Connection,
    pub instance_name: String,
    pub login_user: String,
    pub info: SessionInfo,
}

const MAX_CONNECT_ATTEMPTS: usize = 3;
const CANCEL_POLL: Duration = Duration::from_millis(25);
const MIN_PROBE_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_PROBE_TIMEOUT: Duration = Duration::from_secs(30);
static CONNECT_ATTEMPTS: AtomicUsize = AtomicUsize::new(0);

/// Bounds a configured idle check. A shorter deadline fails on every real
/// network, and a longer one exceeds the call timeout the check replaces.
pub(super) fn probe_timeout(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds).clamp(MIN_PROBE_TIMEOUT, MAX_PROBE_TIMEOUT)
}

/// Checks an idle session in one round trip before the worksheet sends SQL.
pub(super) fn probe(connection: &Connection, timeout: Duration) -> Result<()> {
    Ok(connection.ping_with_deadline(timeout)?)
}

struct ConnectPermit;

impl ConnectPermit {
    fn acquire() -> Result<Self> {
        CONNECT_ATTEMPTS
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |active| {
                (active < MAX_CONNECT_ATTEMPTS).then_some(active + 1)
            })
            .map(|_| Self)
            .map_err(|_| Error::Driver("Previous Oracle connection attempts are still closing."))
    }
}

impl Drop for ConnectPermit {
    fn drop(&mut self) {
        CONNECT_ATTEMPTS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Candidate {
    pub(super) fn open(request: &ConnectionReply, cancel: &AtomicBool) -> Result<Self> {
        let interrupt = oracledb::LoginInterrupt::default();
        let candidate = Self::open_interruptible(request, cancel, &interrupt)?;
        interrupt.finish();
        Ok(candidate)
    }

    pub(super) fn open_interruptible(
        request: &ConnectionReply,
        cancel: &AtomicBool,
        interrupt: &oracledb::LoginInterrupt,
    ) -> Result<Self> {
        // This driver flag prints packets, including authentication, to stdout.
        if std::env::var_os("RSO_DEBUG_PACKETS").is_some() {
            return Err(Error::Input(
                "Remove RSO_DEBUG_PACKETS from the environment before connecting.".into(),
            ));
        }
        check_cancel(cancel)?;
        let permit = ConnectPermit::acquire()?;
        let request = request.clone();
        let deadline = Instant::now() + Duration::from_secs(request.connect_timeout.clamp(1, 600));
        let socket = interrupt.clone();
        let (send, receive) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("sqltools-oracle-login".into())
            .spawn(move || {
                let _permit = permit;
                // The synchronous driver can outlive the caller while resolving or handshaking.
                let result = Self::open_blocking(request, deadline, socket);
                let _ = send.send(result);
            })
            .map_err(|_| Error::Driver("Could not start the Oracle connection attempt."))?;

        let result = loop {
            if let Err(error) = check_cancel(cancel) {
                break Err(error);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break Err(Error::ConnectDeadline);
            }
            match receive.recv_timeout(remaining.min(CANCEL_POLL)) {
                Ok(result) => break result,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(Error::Driver("The Oracle connection attempt stopped."));
                }
            }
        };
        let result = check_cancel(cancel).and(result);
        if result.is_err() {
            interrupt.cancel();
        }
        result
    }

    fn open_blocking(
        request: ConnectionReply,
        deadline: Instant,
        interrupt: oracledb::LoginInterrupt,
    ) -> Result<Self> {
        let Credentials { profile, password } = &request.credentials;
        let timeout = Duration::from_secs(request.timeout.clamp(1, 600));
        let remaining = || -> Result<Duration> {
            if interrupt.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let time = deadline.saturating_duration_since(Instant::now());
            if time.is_zero() {
                Err(Error::ConnectDeadline)
            } else {
                Ok(time)
            }
        };
        let transport_timeout = remaining()?.min(Duration::from_secs(3));
        let endpoint = endpoint(profile, Some(transport_timeout))?;
        let mut config = oracledb::Config::default()
            .set_login_interrupt(interrupt.clone())
            .set_driver_name("SQLTools Rust")
            .set_credentials(profile.username.trim(), password)
            .set_transport_connect_timeout(Some(transport_timeout))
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
        let candidate = || -> Result<Self> {
            let connection = oracledb::connect(config)?;
            let set_login_timeout = || -> Result<()> {
                connection.set_call_timeout(Some(timeout.min(remaining()?)))?;
                Ok(())
            };
            set_login_timeout()?;
            connection.execute("ALTER SESSION SET NLS_NUMERIC_CHARACTERS='.,'", &[])?;
            set_login_timeout()?;
            let schema = connection
                .query_row(
                    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM SYS.DUAL",
                    &[],
                )?
                .get(0)?;
            let instance_name = connection.instance_name()?.to_owned();
            if request.dbms_output {
                set_login_timeout()?;
                set_dbms_output(&connection, true)?;
            }
            if profile.read_only {
                set_login_timeout()?;
                connection.execute("SET TRANSACTION READ ONLY", &[])?;
            }
            remaining()?;
            connection.set_call_timeout(Some(timeout))?;
            Ok(Self {
                connection,
                instance_name,
                login_user: profile.username.trim().into(),
                info: SessionInfo {
                    connection: Some(label(profile)),
                    schema,
                    read_only: profile.read_only,
                    autocommit: profile.autocommit,
                    dbms_output: request.dbms_output,
                    ..SessionInfo::default()
                },
            })
        };
        candidate().map_err(|error| match error {
            Error::Lost | Error::Timeout => Error::Driver(
                "Could not establish the connection. Check the host, port and network.",
            ),
            error => error,
        })
    }
}

pub(super) fn set_dbms_output(connection: &Connection, enabled: bool) -> Result<()> {
    connection.execute(
        if enabled {
            "BEGIN SYS.DBMS_OUTPUT.ENABLE(NULL); END;"
        } else {
            "BEGIN SYS.DBMS_OUTPUT.DISABLE; END;"
        },
        &[],
    )?;
    Ok(())
}

fn label(profile: &Profile) -> String {
    if !profile.name.trim().is_empty() {
        return profile.name.clone();
    }
    let database = profile.database.trim();
    let database = if profile.target == Target::Tns && database.starts_with('(') {
        "Oracle"
    } else {
        database
    };
    format!("{}@{database}", profile.username.trim())
}

fn endpoint(profile: &Profile, timeout: Option<Duration>) -> Result<String> {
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
    if timeout.is_none() && profile.target == Target::Service {
        let scheme = if profile.tcps { "tcps:" } else { "" };
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        return Ok(format!("{scheme}//{host}:{}/{database}", profile.port));
    }
    let key = if profile.target == Target::Sid {
        "SID"
    } else {
        "SERVICE_NAME"
    };
    let protocol = if profile.tcps { "TCPS" } else { "TCP" };
    let limits = timeout.map_or_else(String::new, |timeout| {
        let seconds = timeout.as_secs().max(1);
        format!("(CONNECT_TIMEOUT={seconds})(TRANSPORT_CONNECT_TIMEOUT={seconds})(RETRY_COUNT=0)")
    });
    Ok(format!(
        "(DESCRIPTION={limits}(ADDRESS=(PROTOCOL={protocol})(HOST={host})(PORT={}))(CONNECT_DATA=({key}={database})))",
        profile.port
    ))
}

impl Profile {
    /// Format a command for the SQL*Plus prompt, independent of the host shell.
    pub(crate) fn sqlplus_connect(&self, shown_password: Option<&str>) -> Result<(String, bool)> {
        let user = self.username.trim();
        let address = endpoint(self, None)?;
        if user.is_empty() || user.chars().chain(address.chars()).any(char::is_control) {
            return Err(Error::Input(
                "SQL*Plus requires a user and a single-line address.".into(),
            ));
        }
        let proxy = user.strip_suffix(']').and_then(|s| s.split_once('['));
        let user = if oracledb::is_simple_sql_name(user)
            || proxy.is_some_and(|(account, client)| {
                oracledb::is_simple_sql_name(account) && oracledb::is_simple_sql_name(client)
            }) {
            user.to_owned()
        } else if !user.contains('"') {
            format!(r#""{user}""#)
        } else {
            return Err(Error::Input(
                "Check the quoting of the SQL*Plus username.".into(),
            ));
        };
        let quote = if !address.contains('"') {
            '"'
        } else if !address.contains('\'') {
            '\''
        } else {
            return Err(Error::Input(
                "Use a TNS alias for an address containing both quote styles.".into(),
            ));
        };
        // SQL*Plus expands substitution variables even inside a quoted CONNECT password.
        let password = shown_password.filter(|p| {
            !p.is_empty() && !p.contains(['"', '&']) && !p.chars().any(char::is_control)
        });
        let role = match self.role {
            Role::Normal => "",
            Role::Sysdba => " AS SYSDBA",
            Role::Sysoper => " AS SYSOPER",
        };
        // Easy Connect Plus addresses can contain '&' between connection parameters.
        let define = if user.contains('&') || address.contains('&') {
            "SET DEFINE OFF\n"
        } else {
            ""
        };
        let command = match password {
            Some(password) => {
                format!(r#"{define}CONNECT {user}/"{password}"@{quote}{address}{quote}{role}"#)
            }
            None => format!("{define}CONNECT {user}@{quote}{address}{quote}{role}"),
        };
        Ok((command, password.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_probe_timeout_stays_between_a_round_trip_and_the_call_timeout() {
        assert_eq!(probe_timeout(0), MIN_PROBE_TIMEOUT);
        assert_eq!(probe_timeout(750), Duration::from_millis(750));
        assert_eq!(probe_timeout(u64::MAX), MAX_PROBE_TIMEOUT);
    }

    #[test]
    fn sqlplus_preserves_service_sid_alias_transport_and_login_role() {
        let mut profile = Profile {
            username: "demo".into(),
            ..Default::default()
        };
        let command = |p: &Profile| p.sqlplus_connect(None).unwrap().0;
        assert_eq!(
            command(&profile),
            r#"CONNECT demo@"//localhost:1521/FREEPDB1""#
        );
        profile.host = "::1".into();
        profile.tcps = true;
        assert_eq!(
            command(&profile),
            r#"CONNECT demo@"tcps://[::1]:1521/FREEPDB1""#
        );
        profile.target = Target::Sid;
        profile.role = Role::Sysoper;
        assert_eq!(
            command(&profile),
            r#"CONNECT demo@"(DESCRIPTION=(ADDRESS=(PROTOCOL=TCPS)(HOST=::1)(PORT=1521))(CONNECT_DATA=(SID=FREEPDB1)))" AS SYSOPER"#
        );
        profile.target = Target::Tns;
        profile.role = Role::Sysdba;
        profile.database = "ACCOUNTING".into();
        profile.username = "admin[reporter]".into();
        assert_eq!(
            command(&profile),
            r#"CONNECT admin[reporter]@"ACCOUNTING" AS SYSDBA"#
        );
        profile.database = r#"(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST="db")(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=demo)))"#.into();
        assert_eq!(
            command(&profile),
            format!("CONNECT admin[reporter]@'{}' AS SYSDBA", profile.database)
        );
    }

    #[test]
    fn sqlplus_quotes_visible_credentials_and_prompts_for_substitution_characters() {
        let mut profile = Profile {
            target: Target::Tns,
            username: "Test User".into(),
            database: "TEST".into(),
            ..Default::default()
        };
        assert_eq!(
            profile.sqlplus_connect(Some("a /@' !")).unwrap(),
            (r#"CONNECT "Test User"/"a /@' !"@"TEST""#.into(), true)
        );
        for password in ["a&name", "a\"b", "a\nb", ""] {
            assert_eq!(
                profile.sqlplus_connect(Some(password)).unwrap(),
                (r#"CONNECT "Test User"@"TEST""#.into(), false)
            );
        }
        profile.database = "//db:1521/demo?retry_count=0&connect_timeout=4".into();
        assert!(
            profile
                .sqlplus_connect(None)
                .unwrap()
                .0
                .starts_with("SET DEFINE OFF\nCONNECT ")
        );
        profile.database = "TEST\nEXIT".into();
        assert!(profile.sqlplus_connect(None).is_err());
    }
}
