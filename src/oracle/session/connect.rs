use std::{sync::atomic::AtomicBool, time::Duration};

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

impl Candidate {
    pub(super) fn open(request: &ConnectionReply, cancel: &AtomicBool) -> Result<Self> {
        // This driver flag prints packets, including authentication, to stdout.
        if std::env::var_os("RSO_DEBUG_PACKETS").is_some() {
            return Err(Error::Input(
                "Remove RSO_DEBUG_PACKETS from the environment before connecting.".into(),
            ));
        }
        check_cancel(cancel)?;
        let Credentials { profile, password } = &request.credentials;
        let timeout = Duration::from_secs(request.timeout.clamp(1, 600));
        let endpoint = endpoint(profile, timeout)?;
        let mut config = oracledb::Config::default()
            .set_driver_name("SQLTools Rust")
            .set_credentials(profile.username.trim(), password)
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
        let candidate = || -> Result<Self> {
            let connection = oracledb::connect(config)?;
            connection.set_call_timeout(Some(timeout))?;
            check_cancel(cancel)?;
            connection.execute("ALTER SESSION SET NLS_NUMERIC_CHARACTERS='.,'", &[])?;
            let schema = connection
                .query_row(
                    "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM SYS.DUAL",
                    &[],
                )?
                .get(0)?;
            let instance_name = connection.instance_name()?.to_owned();
            check_cancel(cancel)?;
            if request.dbms_output {
                set_dbms_output(&connection, true)?;
            }
            if profile.read_only {
                connection.execute("SET TRANSACTION READ ONLY", &[])?;
            }
            check_cancel(cancel)?;
            Ok(Self {
                connection,
                instance_name,
                login_user: profile.username.trim().into(),
                info: SessionInfo {
                    connection: Some(label(profile)),
                    schema,
                    read_only: profile.read_only,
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
