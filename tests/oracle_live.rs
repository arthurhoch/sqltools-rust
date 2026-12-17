#[path = "oracle_live/vpn.rs"]
mod vpn;

use std::{
    error::Error,
    time::{Duration, Instant},
};

use sqltools_rust::oracle::{
    Bind, BindType, Cell, Credentials, DdlOptions, Event, Grid, Identifier, ObjectAdministration,
    ObjectDetails, ObjectName, ObjectRef, ObjectResolution, Profile, ResolvedTarget, SessionInfo,
    Task, Transaction, Worker,
};
use sqltools_rust::script::{TokenKind, tokens};
use zeroize::Zeroizing;

fn invoke(worker: &Worker, task: Task) -> Result<Vec<Event>, Box<dyn Error>> {
    let timeout = match task {
        Task::Ddl(_) | Task::DdlWithOptions { .. } => Duration::from_secs(120),
        _ => Duration::from_secs(60),
    };
    assert!(worker.submit(task, 1));
    collect_with_timeout(worker, timeout)
}

fn collect(worker: &Worker) -> Result<Vec<Event>, Box<dyn Error>> {
    collect_with_timeout(worker, Duration::from_secs(60))
}

fn collect_with_timeout(worker: &Worker, timeout: Duration) -> Result<Vec<Event>, Box<dyn Error>> {
    let mut events = Vec::new();
    let mut error = None;
    loop {
        let (id, event) = worker.events.recv_timeout(timeout)?;
        assert_eq!(id, 1);
        match event {
            Event::Finished => return error.map_or(Ok(events), Err),
            Event::Error { line, message } => {
                error.get_or_insert_with(|| format!("Worksheet line {line:?}: {message}").into());
            }
            Event::Substitution { .. } | Event::ConnectionPrompt { .. } => {
                worker.cancel();
                error.get_or_insert_with(|| "Worksheet requested unexpected input".into());
            }
            event => events.push(event),
        }
    }
}

fn run(worker: &Worker, sql: &str, rows: usize) -> Result<Vec<Event>, Box<dyn Error>> {
    invoke(worker, worksheet(sql, 1, rows))
}

fn worksheet(text: &str, start_line: usize, rows: usize) -> Task {
    Task::Run {
        source: text.into(),
        start_line,
        rows,
        statistics: false,
        halt_on_error: true,
        progressive: false,
        idle_probe_timeout_ms: 750,
    }
}

fn worksheet_with_probe(text: &str, idle_probe_timeout_ms: u64) -> Task {
    Task::Run {
        source: text.into(),
        start_line: 1,
        rows: 1,
        statistics: false,
        halt_on_error: true,
        progressive: false,
        idle_probe_timeout_ms,
    }
}

fn grid(events: &[Event]) -> Result<&Grid, Box<dyn Error>> {
    events
        .iter()
        .find_map(|event| match event {
            Event::Grid(grid) | Event::QueryResult { grid, .. } => Some(grid),
            _ => None,
        })
        .ok_or_else(|| "No query result was emitted".into())
}

fn status(events: &[Event]) -> Result<&SessionInfo, Box<dyn Error>> {
    events
        .iter()
        .find_map(|event| match event {
            Event::Status(info) => Some(info),
            _ => None,
        })
        .ok_or_else(|| "No session status was emitted".into())
}

fn ddl_tokens(worker: &Worker, object: ObjectRef) -> Result<Vec<String>, Box<dyn Error>> {
    let events = invoke(worker, Task::Ddl(vec![object]))?;
    let ddl = ddl_text(&events)?;
    Ok(significant_ddl_tokens(ddl))
}

fn ddl_text(events: &[Event]) -> Result<&str, Box<dyn Error>> {
    events
        .iter()
        .find_map(|event| match event {
            Event::Ddl { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .ok_or_else(|| "Object DDL was absent".into())
}

fn significant_ddl_tokens(ddl: &str) -> Vec<String> {
    tokens(ddl)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|token| ddl[token.bytes].trim_matches('"').to_ascii_uppercase())
        .collect()
}

#[test]
fn substitution_resumes_same_script_and_cancellation_releases_the_worker()
-> Result<(), Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    let state = invoke(&worker, Task::SetSubstitution(true))?;
    assert!(status(&state)?.substitution);
    assert!(!worker.provide_substitution(String::new()));

    let source = "PROMPT &value / &value\nPROMPT &&alias.. &alias\nUNDEFINE _USER\nPROMPT Stop at &_USER\nPROMPT must not run";
    assert!(worker.submit(worksheet(source, 20, 5), 2));
    let mut answers = ["first", "", "remembered"].into_iter();
    let mut requested = Vec::new();
    let mut output = Vec::new();
    let mut cancelled = false;
    loop {
        let (id, event) = worker.events.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(id, 2);
        match event {
            Event::Substitution { variable, line } => {
                requested.push((variable, line));
                assert!(!worker.submit(Task::Disconnect, 3));
                if let Some(value) = answers.next() {
                    assert!(worker.provide_substitution(value.into()));
                } else {
                    worker.cancel();
                }
            }
            Event::Output(text) => output.push(text),
            Event::Error { line, message } => {
                assert_eq!(line, Some(23));
                cancelled = message.contains("Cancellation requested");
            }
            Event::Finished => break,
            _ => {}
        }
    }

    assert_eq!(
        requested,
        [
            ("VALUE".into(), 20),
            ("VALUE".into(), 20),
            ("ALIAS".into(), 21),
            ("_USER".into(), 23)
        ]
    );
    assert_eq!(output, ["first / ", "remembered. remembered"]);
    assert!(cancelled);
    let next = run(&worker, "PROMPT &alias", 5)?;
    assert!(
        next.iter()
            .any(|event| matches!(event, Event::Output(text) if text == "remembered"))
    );
    let predefined = run(
        &worker,
        "PROMPT [&_USER|&_CONNECT_IDENTIFIER]\nDEFINE _USER = override\nPROMPT [&_USER]\nDISCONNECT\nPROMPT [&_USER|&_CONNECT_IDENTIFIER]",
        5,
    )?;
    let messages: Vec<_> = predefined
        .iter()
        .filter_map(|event| match event {
            Event::Output(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, ["[|]", "[override]", "[|]"]);
    run(&worker, "DEFINE _USER = override", 5)?;
    let next = run(&worker, "PROMPT [&_USER]", 5)?;
    assert!(
        next.iter()
            .any(|event| matches!(event, Event::Output(text) if text == "[]"))
    );
    let next = run(
        &worker,
        "SET DEFINE OFF\nDEFINE alias = changed\nPROMPT &alias",
        5,
    )?;
    assert!(!status(&next)?.substitution);
    assert!(
        next.iter()
            .any(|event| matches!(event, Event::Output(text) if text == "&alias"))
    );
    Ok(())
}

#[test]
fn legacy_script_commands_skip_unsupported_lines_and_render_scalar_binds()
-> Result<(), Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    let events = run(
        &worker,
        "SPOOL scratch.txt\n@@local_child.sql\nWHENEVER SQLERROR EXIT\nDESCRIBE table_name\nSET HEAD OFF\nVAR letter CHAR(2)\nVAR amount BINARY_DOUBLE\nVAR day DATE\nVAR document CLOB\nPRINT letter\nPROMPT continued",
        2,
    )?;
    let outputs: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Output(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        outputs
            == [
                "SPOOL is unsupported. Skipped.",
                "@ is unsupported. Skipped.",
                "WHENEVER is unsupported. Skipped.",
                "DESCRIBE is unsupported. Skipped.",
                "SET is unsupported. Skipped.",
                "continued"
            ]
    );
    let printed = grid(&events)?;
    assert!(printed.title == "PRINT LETTER");
    assert!(printed.columns[0].data_type == "CHAR" && printed.rows[0][0] == Cell::Null);
    assert!(events.iter().any(|event| matches!(event, Event::Bindings(binds) if binds.iter().any(|(name, bind)| name == "LETTER" && bind.kind == BindType::Char && bind.length == Some(2)))));
    let invalid = run(&worker, "VARIABLE too_long VARCHAR2(4001)", 2)
        .err()
        .ok_or("Oversized declaration succeeded")?;
    assert!(invalid.to_string().contains("between 1 and 4000"));
    Ok(())
}

#[test]
fn cancelling_an_interactive_connect_stops_the_script() -> Result<(), Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    assert!(worker.submit(
        worksheet("CONNECT -- choose connection\nPROMPT cannot execute", 7, 1),
        4
    ));
    let wait = Duration::from_secs(5);
    let (id, prompt) = worker.events.recv_timeout(wait)?;
    assert_eq!(id, 4);
    assert!(matches!(prompt, Event::ConnectionPrompt { line: 7 }));
    assert!(!worker.provide_substitution(String::new()));
    worker.cancel();
    let mut cancelled = false;
    loop {
        let (id, event) = worker.events.recv_timeout(wait)?;
        assert_eq!(id, 4);
        match event {
            Event::Error { line, .. } => cancelled = line == Some(7),
            Event::Finished => break,
            Event::Output(_) => return Err("Script continued after connection cancellation".into()),
            _ => {}
        }
    }
    assert!(cancelled);
    Ok(())
}

fn fixture_credentials() -> Result<Credentials, Box<dyn Error>> {
    let port = std::env::var("SQLTOOLS_TEST_PORT")?.parse()?;
    let password = Zeroizing::new(std::env::var("SQLTOOLS_TEST_PASSWORD")?);
    let profile = Profile {
        username: "SQLTOOLS_TEST".into(),
        host: "127.0.0.1".into(),
        port,
        ..Default::default()
    };
    Ok(Credentials { profile, password })
}

fn connected_worker() -> Result<Worker, Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    let session = invoke(
        &worker,
        Task::Connect {
            credentials: fixture_credentials()?,
            timeout: 20,
            connect_timeout: 15,
            dbms_output: false,
        },
    )?;
    assert_eq!(status(&session)?.schema, "SQLTOOLS_TEST");
    Ok(worker)
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn autocommit_is_per_session_and_commits_only_successful_writes() -> Result<(), Box<dyn Error>> {
    let observer = connected_worker()?;
    let writer = Worker::start(|| {})?;
    let mut credentials = fixture_credentials()?;
    credentials.profile.autocommit = true;
    let login = invoke(
        &writer,
        Task::Connect {
            credentials,
            timeout: 20,
            connect_timeout: 15,
            dbms_output: false,
        },
    )?;
    assert!(status(&login)?.autocommit);
    assert!(!status(&invoke(&observer, Task::Ping)?)?.autocommit);

    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let table = format!("ST_COMMIT_{}", &suffix[..12]);
    let fixtures = [(
        format!("CREATE TABLE {table} (id NUMBER PRIMARY KEY, n NUMBER);"),
        format!("DROP TABLE {table} PURGE;"),
    )];
    with_fixtures(&observer, &fixtures, || {
        let insert = format!("INSERT INTO {table} VALUES (1, 0);");
        let update = format!("UPDATE {table} SET n = n + 1 WHERE id = 1;");
        let visible = || -> Result<String, Box<dyn Error>> {
            let events = run(
                &observer,
                &format!("SELECT n FROM {table} WHERE id = 1;"),
                1,
            )?;
            Ok(grid(&events)?.rows[0][0].text().to_owned())
        };
        assert!(!status(&run(&writer, &insert, 1)?)?.pending_transaction);
        assert_eq!(visible()?, "0");
        for expected in ["1", "2"] {
            run(&writer, &update, 1)?;
            assert_eq!(visible()?, expected);
        }
        let lock = format!("SELECT n FROM {table} WHERE id = 1 FOR UPDATE NOWAIT;");
        run(&writer, &lock, 1)?;
        run(&writer, "SELECT 1 FROM dual;", 1)?;
        assert!(run(&writer, &insert, 1).is_err());
        assert!(status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        assert!(run(&observer, &lock, 1).is_err());
        assert!(!status(&invoke(&observer, Task::Ping)?)?.pending_transaction);
        assert!(
            run(
                &writer,
                &format!("SELECT missing_column FROM {table} FOR UPDATE"),
                1
            )
            .is_err()
        );
        assert!(status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        invoke(&observer, Task::Transaction(Transaction::Rollback))?;

        let block = format!("BEGIN UPDATE {table} SET n = 3 WHERE id = 1; END;\n/");
        assert!(!status(&run(&writer, &block, 1)?)?.pending_transaction);
        assert_eq!(visible()?, "3");
        let failed_block = format!("BEGIN UPDATE {table} SET n = 99; RAISE VALUE_ERROR; END;\n/");
        assert!(run(&writer, &failed_block, 1).is_err());
        assert_eq!(visible()?, "3");
        assert!(status(&invoke(&writer, Task::Reconnect)?)?.autocommit);
        assert!(run(&writer, &format!("{update}\n{insert}"), 1).is_err());
        invoke(&writer, Task::Transaction(Transaction::Rollback))?;
        assert_eq!(visible()?, "4");

        run(&observer, &update, 1)?;
        let read = run(&writer, &format!("SELECT n FROM {table} WHERE id = 1;"), 1)?;
        assert_eq!(grid(&read)?.rows[0][0].text(), "4");
        invoke(&observer, Task::Transaction(Transaction::Rollback))?;
        run(&writer, "SET AUTOCOMMIT OFF", 1)?;
        assert!(run(&writer, &insert, 1).is_err());
        assert!(!status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        run(&writer, &update, 1)?;
        assert!(run(&writer, &insert, 1).is_err());
        assert!(status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        run(&writer, "ROLLBACK", 1)?;
        assert_eq!(visible()?, "4");
        run(
            &writer,
            &format!("UPDATE {table} SET n = 4 WHERE id = 1"),
            1,
        )?;
        assert!(run(&writer, "BEGIN COMMIT; RAISE VALUE_ERROR; END;\n/", 1).is_err());
        assert!(!status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        let manual = run(
            &writer,
            &format!("set autocommit off; -- manual\n{update}"),
            1,
        )?;
        assert!(!status(&manual)?.autocommit);
        assert!(status(&invoke(&writer, Task::Ping)?)?.pending_transaction);
        assert_eq!(visible()?, "4");
        run(&writer, "ROLLBACK;", 1)?;
        let automatic = run(&writer, &format!("set auto on\n{update}"), 1)?;
        assert!(status(&automatic)?.autocommit);
        assert_eq!(visible()?, "5");
        let invalid = Task::Run {
            source: format!("SET AUTOCOMMIT INVALID\n{update}"),
            start_line: 1,
            rows: 1,
            statistics: false,
            halt_on_error: false,
            progressive: true,
            idle_probe_timeout_ms: 750,
        };
        assert!(invoke(&writer, invalid).is_err());
        assert_eq!(visible()?, "5");
        run(&writer, "SET AUTO OFF", 1)?;
        assert!(status(&invoke(&writer, Task::Reconnect)?)?.autocommit);
        assert!(!status(&invoke(&writer, Task::Disconnect)?)?.autocommit);
        Ok(())
    })
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn reconnect_preserves_a_session_on_candidate_failure_and_opens_a_fresh_session()
-> Result<(), Box<dyn Error>> {
    let observer = connected_worker()?;
    run(&observer, "ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;", 5)?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table = format!("ST_RECONNECT_{suffix}");
    let fixtures = [(
        format!("CREATE TABLE {table} (id NUMBER);"),
        format!("DROP TABLE {table} PURGE;"),
    )];
    let (
        rejected_login,
        pending_error,
        retained,
        kept_cursor,
        retained_locks,
        fresh_identity,
        cursor_closed,
        forgets_when_disconnected,
    ) = with_fixtures(&observer, &fixtures, || {
        run(
            &observer,
            &format!("INSERT INTO {table} VALUES (1);\nCOMMIT;"),
            5,
        )?;
        let worker = connected_worker()?;
        let generation = status(&invoke(&worker, Task::Ping)?)?.generation;
        let sid = || -> Result<String, Box<dyn Error>> {
            let events = run(
                &worker,
                "SELECT SYS_CONTEXT('USERENV', 'SID') FROM SYS.DUAL;",
                1,
            )?;
            Ok(grid(&events)?.rows[0][0].text().into())
        };
        let old_sid = sid()?;
        let pending = run(
            &worker,
            &format!(
                "INSERT INTO {table} VALUES (9);\nSELECT LEVEL FROM SYS.DUAL CONNECT BY LEVEL <= 5;"
            ),
            1,
        )?;
        let cursor = grid(&pending)?.more.ok_or("Expected a pending cursor")?;
        let pending_error = invoke(&worker, Task::Reconnect)
            .err()
            .ok_or("Reconnect accepted pending work")?;
        let mut wrong = fixture_credentials()?;
        wrong.password.push_str("-incorrect-fixture");
        let failed = invoke(
            &worker,
            Task::Connect {
                credentials: wrong,
                timeout: 1,
                connect_timeout: 5,
                dbms_output: true,
            },
        );
        let after_error = invoke(&worker, Task::Ping)?;
        let unchanged = status(&after_error)?;
        let retained = unchanged.generation == generation
            && unchanged.pending_transaction
            && unchanged.can_reconnect;
        let more = invoke(&worker, Task::Fetch { cursor, rows: 1 })?;
        let kept_cursor = grid(&more)?.rows[0][0].text() == "2";
        invoke(&worker, Task::Transaction(Transaction::Rollback))?;
        let locked = run(
            &worker,
            &format!("SELECT id FROM {table} WHERE id = 1 FOR UPDATE;"),
            1,
        )?;
        let retained_locks =
            status(&locked)?.pending_transaction && invoke(&worker, Task::Reconnect).is_err();
        invoke(&worker, Task::Transaction(Transaction::Rollback))?;
        invoke(&worker, Task::DbmsOutput(true))?;
        invoke(&worker, Task::ReadOnly(true))?;
        let open_cursor = run(
            &worker,
            "SELECT LEVEL FROM SYS.DUAL CONNECT BY LEVEL <= 5;",
            1,
        )?;
        let open_cursor = grid(&open_cursor)?
            .more
            .ok_or("Expected a cursor before reconnect")?;
        let replaced = invoke(&worker, Task::Reconnect)?;
        let fresh = status(&replaced)?;
        let fresh_identity = fresh.generation != generation
            && fresh.can_reconnect
            && fresh.cursors.is_empty()
            && fresh.dbms_output
            && fresh.read_only
            && !fresh.pending_transaction
            && sid()? != old_sid;
        let cursor_closed = invoke(
            &worker,
            Task::Fetch {
                cursor: open_cursor,
                rows: 1,
            },
        )
        .is_err();
        let disconnected = invoke(&worker, Task::Disconnect)?;
        let forgets_when_disconnected =
            !status(&disconnected)?.can_reconnect && invoke(&worker, Task::Reconnect).is_err();
        Ok((
            failed.is_err(),
            pending_error.to_string(),
            retained,
            kept_cursor,
            retained_locks,
            fresh_identity,
            cursor_closed,
            forgets_when_disconnected,
        ))
    })?;
    assert!(
        rejected_login,
        "Fixture should reject the incorrect credentials"
    );
    assert!(pending_error.contains("Commit or roll back"));
    assert!(
        retained && kept_cursor,
        "Failed candidate altered the live connection or cursor"
    );
    assert!(
        retained_locks,
        "Reconnect discarded an open SELECT FOR UPDATE transaction"
    );
    assert!(
        fresh_identity && cursor_closed,
        "Reconnect reused state from the previous session"
    );
    assert!(
        forgets_when_disconnected,
        "Explicit Disconnect retained the reconnect credentials"
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn worksheet_fetch_window_keeps_page_boundaries_and_select_output() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let stats_available = std::env::var("SQLTOOLS_TEST_STATS_AVAILABLE").as_deref() == Ok("1");
    if stats_available {
        invoke(
            &worker,
            Task::Run {
                source: "SELECT 1 FROM SYS.DUAL".into(),
                start_line: 1,
                rows: 1,
                statistics: true,
                halt_on_error: true,
                progressive: false,
                idle_probe_timeout_ms: 750,
            },
        )?;
    }
    let started = Instant::now();
    let query = "SELECT LEVEL FROM SYS.DUAL CONNECT BY LEVEL <= 1101";
    let first = invoke(
        &worker,
        Task::Run {
            source: query.into(),
            start_line: 1,
            rows: 1_000,
            statistics: stats_available,
            halt_on_error: true,
            progressive: false,
            idle_probe_timeout_ms: 750,
        },
    )?;
    let elapsed = started.elapsed();
    assert!(first.iter().any(
        |event| matches!(event, Event::QueryResult { query: submitted, .. } if submitted == query)
    ));
    let first_page = grid(&first)?;
    assert!(first_page.rows.len() == 1_000 && first_page.rows[999][0].text() == "1000");
    if stats_available {
        let count_round_trips = |events: &[Event]| -> Result<u32, Box<dyn Error>> {
            let stats = events
                .iter()
                .find_map(|event| match event {
                    Event::Statistics(grid) => Some(grid),
                    _ => None,
                })
                .ok_or("Session statistics were absent")?;
            let row = stats
                .rows
                .iter()
                .find(|row| row[0].text() == "SQL*Net roundtrips to/from client")
                .ok_or("Round-trip counter was absent")?;
            Ok(row[1].text().parse()?)
        };
        let roundtrips = count_round_trips(&first)?;
        let progressive = invoke(
            &worker,
            Task::Run {
                source: query.into(),
                start_line: 1,
                rows: 1_000,
                statistics: true,
                halt_on_error: true,
                progressive: true,
                idle_probe_timeout_ms: 750,
            },
        )?;
        let preview = grid(&progressive)?;
        assert_eq!(preview.rows.len(), 64);
        let (cursor_id, rest) = progressive
            .iter()
            .find_map(|event| match event {
                Event::QueryPage { cursor, grid } => Some((*cursor, grid)),
                _ => None,
            })
            .ok_or("The progressive page was not completed")?;
        assert_eq!(preview.more, Some(cursor_id));
        assert_eq!(rest.more, Some(cursor_id));
        let rows = preview.rows.iter().chain(&rest.rows);
        assert!(
            rows.eq(first_page.rows.iter()),
            "Progressive delivery changed the page"
        );
        let tail = invoke(
            &worker,
            Task::Fetch {
                cursor: cursor_id,
                rows: 1000,
            },
        )?;
        let tail = grid(&tail)?;
        assert_eq!(tail.rows.len(), 101);
        assert_eq!(tail.rows[0][0].text(), "1001");
        assert!(tail.more.is_none());
        let progressive_trips = count_round_trips(&progressive)?;
        assert!(
            progressive_trips <= roundtrips,
            "Progressive delivery took {progressive_trips} round trips, eager delivery took {roundtrips}"
        );
        if std::env::var("SQLTOOLS_TEST_REPORT_TIMINGS").as_deref() == Ok("1") {
            eprintln!(
                "Fixture 1,000-row first page: {roundtrips} eager / {progressive_trips} progressive round trips, {} ms eager elapsed",
                elapsed.as_millis()
            );
        }
        assert!(
            (1..=6).contains(&roundtrips),
            "Numeric result required an unexpected number of Oracle round trips"
        );
    }
    let remaining = invoke(
        &worker,
        Task::Fetch {
            cursor: first_page.more.ok_or("Next result page was absent")?,
            rows: 1_000,
        },
    )?;
    let remaining = grid(&remaining)?;
    assert!(
        remaining.rows.len() == 101
            && remaining.more.is_none()
            && remaining.rows[0][0].text() == "1001"
    );

    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let function = format!("ST_SELECT_OUT_{suffix}");
    let fixtures = [(
        format!(
            "CREATE FUNCTION {function} RETURN NUMBER AS BEGIN SYS.DBMS_OUTPUT.PUT_LINE('fixture select output'); RETURN 1; END;\n/"
        ),
        format!("DROP FUNCTION {function};"),
    )];
    let result = with_fixtures(&worker, &fixtures, || {
        invoke(&worker, Task::DbmsOutput(true))?;
        run(&worker, &format!("SELECT {function}() FROM SYS.DUAL;"), 1)
    })?;
    assert!(result.iter().any(
        |event| matches!(event, Event::Output(text) if text.contains("fixture select output"))
    ));
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn progressive_query_delivers_the_same_rows_and_loads_large_values_on_demand()
-> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let progressive = |source: &str, rows| Task::Run {
        source: source.into(),
        start_line: 1,
        rows,
        statistics: false,
        halt_on_error: true,
        progressive: true,
        idle_probe_timeout_ms: 750,
    };
    let events = invoke(
        &worker,
        progressive("SELECT LEVEL FROM SYS.DUAL CONNECT BY LEVEL <= 130", 100),
    )?;
    let first = grid(&events)?;
    assert_eq!(first.rows.len(), 64);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::QueryResult { filling: true, .. }))
    );
    let (cursor, page) = events
        .iter()
        .find_map(|event| match event {
            Event::QueryPage { cursor, grid } => Some((*cursor, grid)),
            _ => None,
        })
        .ok_or("The rest of the first page was absent")?;
    assert_eq!(first.more, Some(cursor));
    assert_eq!(page.more, Some(cursor));
    assert_eq!(page.rows.len(), 36);
    assert_eq!(page.rows[0][0].text(), "65");
    let tail = invoke(&worker, Task::Fetch { cursor, rows: 100 })?;
    let tail = grid(&tail)?;
    assert_eq!(tail.rows.len(), 30);
    assert_eq!(tail.rows[0][0].text(), "101");
    assert!(tail.more.is_none());

    let lob = "TO_CLOB(RPAD('x', 4000, 'x'))";
    let query = format!("SELECT {} AS BODY FROM SYS.DUAL", [lob; 5].join(" || "));
    let result = invoke(&worker, progressive(&query, 1))?;
    let Cell::DeferredLob(lob_ref) = &grid(&result)?.rows[0][0] else {
        return Err("Expected a deferred CLOB from a completed cursor".into());
    };
    let id = lob_ref.id();
    let discarded = invoke(&worker, progressive(&query, 1))?;
    let Cell::DeferredLob(discarded_ref) = &grid(&discarded)?.rows[0][0] else {
        return Err("Expected a deferred CLOB in the second result".into());
    };
    let discarded_id = discarded_ref.id();
    drop(discarded);
    let expired = invoke(&worker, Task::ReadLobPreviews(vec![discarded_id]))
        .err()
        .ok_or("Discarded result still owns its locator")?;
    assert!(expired.to_string().contains("LOB preview expired"));
    let preview = invoke(&worker, Task::ReadLobPreviews(vec![id]))?;
    assert!(
        preview
            .iter()
            .any(|event| matches!(event, Event::LobPreviews(values)
        if values.iter().any(|(key, value)| *key == id && value.text() == "x".repeat(20_000))))
    );

    // A CLOB of exactly 64 KiB used to disappear in the original worksheet.
    let prefix = [lob; 16].join(" || ");
    for length in [65_535, 65_536, 65_537] {
        let query = format!(
            "SELECT {prefix} || TO_CLOB(RPAD('y', {}, 'y')) AS BODY FROM SYS.DUAL",
            length - 64_000
        );
        let result = invoke(&worker, progressive(&query, 1))?;
        let Cell::DeferredLob(handle) = &grid(&result)?.rows[0][0] else {
            return Err("Expected a deferred CLOB at the 64 KiB boundary".into());
        };
        let id = handle.id();
        let expected = format!("{}{}", "x".repeat(64_000), "y".repeat(length - 64_000));
        for task in [
            Task::ReadLobPreviews(vec![id]),
            Task::ReadLobValues(vec![id]),
        ] {
            let events = invoke(&worker, task)?;
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, Event::LobPreviews(values)
                if values.iter().any(|(key, value)| *key == id && value.text() == expected))),
                "CLOB mismatch at {length} bytes"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn large_lob_export_reads_the_entire_value_after_preview() -> Result<(), Box<dyn Error>> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let table = format!("ST_LOB_{}", &suffix[..12]);
    let fixtures = [(
        format!("CREATE TABLE {table} (c CLOB, n NCLOB, b BLOB)"),
        format!("DROP TABLE {table} PURGE"),
    )];
    with_fixtures(&worker, &fixtures, || {
        // The prefix places a surrogate pair across the 32,768-unit read boundary.
        let sql = format!(
            r#"DECLARE
            c CLOB; n NCLOB; b BLOB;
            part VARCHAR2(4000) := RPAD('x', 2046, 'x') || UNISTR('\D83D\DE42');
            raw_part RAW(2000) := UTL_RAW.COPIES(HEXTORAW('00FF'), 1000);
        BEGIN
            INSERT INTO {table} VALUES (EMPTY_CLOB(), EMPTY_CLOB(), EMPTY_BLOB()) RETURNING c,n,b INTO c,n,b;
            DBMS_LOB.WRITEAPPEND(c, 1, '"');
            DBMS_LOB.WRITEAPPEND(n, 1, N'"');
            FOR i IN 1..80 LOOP
                DBMS_LOB.WRITEAPPEND(c, LENGTH2(part), part);
                DBMS_LOB.WRITEAPPEND(n, LENGTH2(part), TO_NCHAR(part));
                DBMS_LOB.WRITEAPPEND(b, 2000, raw_part);
            END LOOP;
            COMMIT;
        END;
        /"#
        );
        run(&worker, &sql, 1)?;
        let result = run(&worker, &format!("SELECT c,n,b FROM {table}"), 1)?;
        let row = &grid(&result)?.rows[0];
        let ids = row
            .iter()
            .map(|cell| match cell {
                Cell::DeferredLob(handle) => Ok(handle.id()),
                _ => Err("Expected a deferred LOB"),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let preview = invoke(&worker, Task::ReadLobPreviews(ids.clone()))?;
        assert!(preview.iter().any(|event| matches!(event, Event::LobPreviews(values) if values.len() == 3 && values.iter().all(|(_, cell)| matches!(cell, Cell::Preview(text) if text.ends_with('…'))))));
        let text = format!("\"{}", format!("{}🙂", "x".repeat(2046)).repeat(80));
        let binary = STANDARD.encode([0_u8, 255].repeat(80_000));
        for _ in 0..2 {
            let complete = invoke(&worker, Task::ReadLobValues(ids.clone()))?;
            let values = complete
                .iter()
                .find_map(|event| match event {
                    Event::LobPreviews(values) => Some(values),
                    _ => None,
                })
                .ok_or("Missing complete LOBs")?;
            assert_eq!(values.len(), 3);
            assert!(matches!(&values[0].1, Cell::Text(value) if value == &text));
            assert!(matches!(&values[1].1, Cell::Text(value) if value == &text));
            assert!(matches!(&values[2].1, Cell::Binary(value) if value == &binary));
        }
        let folder = tempfile::tempdir()?;
        for format in [
            sqltools_rust::oracle::GridFormat::Json,
            sqltools_rust::oracle::GridFormat::Csv,
        ] {
            let source = std::sync::Arc::new(grid(&result)?.clone());
            let path = folder.path().join(format.extension());
            let export = sqltools_rust::oracle::GridFileExport {
                options: Default::default(),
                path: path.clone(),
                area: sqltools_rust::oracle::GridView::new(&source, false).area(),
                grid: source,
                format,
                headers: true,
                transposed: false,
                order: None,
                included: None,
                query: None,
                table: None,
            };
            let events = invoke(&worker, Task::ExportGrid(Box::new(export)))?;
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, Event::ExportSaved(saved) if saved == &path))
            );
            assert!(events.iter().any(|event| matches!(
                event,
                Event::ExportProgress {
                    written: 1,
                    total: 1
                }
            )));
            let file = std::fs::File::open(path)?;
            if format == sqltools_rust::oracle::GridFormat::Json {
                let result: serde_json::Value = serde_json::from_reader(file)?;
                let row = &result["rows"][0];
                assert!(row[0] == text && row[1] == text && row[2] == binary);
            } else {
                let row = csv::Reader::from_reader(file)
                    .records()
                    .next()
                    .ok_or("Missing CSV record")??;
                assert!(row[0] == text && row[1] == text && row[2] == binary);
            }
        }
        drop(result);
        assert!(invoke(&worker, Task::ReadLobValues(ids)).is_err());
        Ok(())
    })
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn interactive_connect_resumes_the_same_typed_bind_script() -> Result<(), Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    assert!(worker.submit(worksheet("CONN\nVAR completion BINARY_DOUBLE\nVAR started DATE\nVAR payload CLOB\nBEGIN\n :completion := 1.25;\n :started := DATE '2026-01-02';\n :payload := TO_CLOB('payload');\nEND;\n/\nPRINT completion\nPRINT started\nPRINT payload", 1, 4), 5));
    let wait = Duration::from_secs(30);
    let (id, prompt) = worker.events.recv_timeout(wait)?;
    assert_eq!(id, 5);
    assert!(matches!(prompt, Event::ConnectionPrompt { line: 1 }));
    assert!(worker.provide_connection(fixture_credentials()?, 20, 15, false));
    let mut printed = Vec::new();
    loop {
        let (id, event) = worker.events.recv_timeout(wait)?;
        assert_eq!(id, 5);
        match event {
            Event::Grid(grid) => printed.push(grid),
            Event::Error { line, message } => {
                return Err(format!("Typed bind worksheet line {line:?}: {message}").into());
            }
            Event::Finished => break,
            _ => {}
        }
    }
    assert!(printed.len() == 3);
    assert!(printed[0].rows[0][0] == Cell::Number("1.25".into()));
    assert!(printed[1].rows[0][0].text().starts_with("2026-01-02"));
    assert!(printed[2].rows[0][0].text() == "payload");
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn session_statistics_have_calibrated_totals_and_never_cross_connections()
-> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let measure = |source: &str| Task::Run {
        source: source.into(),
        start_line: 1,
        rows: 1,
        statistics: true,
        halt_on_error: true,
        progressive: false,
        idle_probe_timeout_ms: 750,
    };
    let events = invoke(&worker, measure("SELECT 1 FROM SYS.DUAL;"))?;
    let statistics = |events: Vec<Event>| {
        events.into_iter().find_map(|event| match event {
            Event::Statistics(grid) => Some(grid),
            _ => None,
        })
    };
    let has_access_warning = events.iter().any(|event| {
        matches!(event, Event::Output(message)
        if message == "Session statistics require access to V$MYSTAT and V$STATNAME.")
    });
    let first = statistics(events);
    match std::env::var("SQLTOOLS_TEST_STATS_AVAILABLE").as_deref() {
        Ok("1") => assert!(
            first.is_some(),
            "Fixture expected permission to read Oracle counters"
        ),
        Ok("0") => assert!(
            has_access_warning,
            "Fixture expected a missing-permission warning"
        ),
        _ => {}
    }
    let Some(first) = first else {
        assert!(
            has_access_warning,
            "Absent statistics should report missing privileges"
        );
        return Ok(());
    };
    assert!(
        first
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>()
            == ["Statistic", "Change", "Total"]
    );
    assert!(
        first
            .rows
            .iter()
            .any(|row| row[0].text() == "SQL*Net roundtrips to/from client"
                && matches!(row[2], Cell::Number(_)))
    );
    assert!(first.rows.iter().any(|row| row[1].text() == "0"));

    assert!(worker.submit(measure("CONNECT\nSELECT 2 FROM SYS.DUAL;"), 5));
    let wait = Duration::from_secs(30);
    assert!(matches!(
        worker.events.recv_timeout(wait)?.1,
        Event::ConnectionPrompt { .. }
    ));
    assert!(worker.provide_connection(fixture_credentials()?, 20, 15, false));
    loop {
        let (_, event) = worker.events.recv_timeout(wait)?;
        match event {
            Event::Statistics(_) => {
                return Err("Statistics included counters from two Oracle connections".into());
            }
            Event::Error { message, .. } => return Err(message.into()),
            Event::Finished => break,
            _ => {}
        }
    }
    let after = invoke(&worker, measure("SELECT 3 FROM SYS.DUAL;"))?;
    assert!(
        statistics(after).is_some(),
        "Replacement session must collect its own counters"
    );
    Ok(())
}

fn test_object(name: &str, kind: &str) -> ObjectRef {
    ObjectRef {
        owner: "SQLTOOLS_TEST".into(),
        name: name.into(),
        kind: kind.into(),
        status: "VALID".into(),
    }
}

fn describe(worker: &Worker, object: ObjectRef) -> Result<ObjectDetails, Box<dyn Error>> {
    invoke(worker, Task::Describe(object))?
        .into_iter()
        .find_map(|event| match event {
            Event::Object(details) => Some(details),
            _ => None,
        })
        .ok_or_else(|| "Object details were absent".into())
}

fn resolve_name(
    worker: &Worker,
    request: ObjectName,
) -> Result<Option<ObjectResolution>, Box<dyn Error>> {
    invoke(
        worker,
        Task::ResolveObject {
            name: request.clone(),
        },
    )?
    .into_iter()
    .find_map(|event| match event {
        Event::ResolvedObject { name, resolution } if name == request => Some(resolution),
        _ => None,
    })
    .ok_or_else(|| "Object resolution event was absent".into())
}

fn prepare_administration(
    worker: &Worker,
    action: ObjectAdministration,
    objects: Vec<ObjectRef>,
) -> Result<String, Box<dyn Error>> {
    invoke(
        worker,
        Task::PrepareObjectAdministration { action, objects },
    )?
    .into_iter()
    .find_map(|event| match event {
        Event::Ddl { text, .. } => Some(text),
        _ => None,
    })
    .ok_or_else(|| "Object administration draft was absent".into())
}

fn object_columns(worker: &Worker, object: &ObjectRef) -> Result<Vec<String>, Box<dyn Error>> {
    invoke(
        worker,
        Task::ObjectColumns {
            object: object.clone(),
        },
    )?
    .into_iter()
    .find_map(|event| match event {
        Event::ObjectColumns {
            object: resolved,
            columns,
        } if &resolved == object => Some(columns),
        _ => None,
    })
    .ok_or_else(|| "Object column event was absent".into())
}

fn section<'a>(details: &'a ObjectDetails, title: &str) -> Result<&'a Grid, Box<dyn Error>> {
    details
        .sections
        .iter()
        .find(|section| section.title == title)
        .ok_or_else(|| format!("Object section {title} was absent").into())
}

fn column(grid: &Grid, name: &str) -> Result<usize, Box<dyn Error>> {
    grid.columns
        .iter()
        .position(|column| column.name == name)
        .ok_or_else(|| format!("Catalog field {name} was absent").into())
}

fn with_fixtures<T>(
    worker: &Worker,
    fixtures: &[(String, String)],
    inspect: impl FnOnce() -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let mut cleanup = Vec::new();
    let result = (|| {
        for (create, drop) in fixtures {
            run(worker, create, 5).map_err(|error| format!("Create Oracle fixture: {error}"))?;
            cleanup.push(drop);
        }
        inspect()
    })();
    let mut cleanup_result = Ok(());
    for drop in cleanup.into_iter().rev() {
        let result = run(worker, drop, 5)
            .map(|_| ())
            .map_err(|error| format!("Remove Oracle fixture: {error}"));
        cleanup_result = cleanup_result.and(result);
    }
    let value = result?;
    cleanup_result?;
    Ok(value)
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn schema_ddl_respects_dependencies_and_preserves_explicit_metadata() -> Result<(), Box<dyn Error>>
{
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let parent = format!("ST_DDL_PARENT_{suffix}");
    let child = format!("ST_DDL_CHILD_{suffix}");
    let view = format!("ST_DDL_VIEW_{suffix}");
    let next_view = format!("ST_DDL_NEXT_{suffix}");
    let type_name = format!("ST_DDL_TYPE_{suffix}");
    let local_index = format!("ST_DDL_LOCAL_{suffix}");
    let fixtures = [
        (
            format!(
                "CREATE TABLE {parent} (id NUMBER PRIMARY KEY, label VARCHAR2(30)) PARTITION BY RANGE (id) (PARTITION p_low VALUES LESS THAN (5), PARTITION p_high VALUES LESS THAN (MAXVALUE));"
            ),
            format!("DROP TABLE {parent} PURGE;"),
        ),
        (
            format!("CREATE TABLE {child} (parent_id NUMBER REFERENCES {parent}(id));"),
            format!("DROP TABLE {child} PURGE;"),
        ),
        (
            format!(
                "CREATE INDEX {local_index} ON {parent}(label) LOCAL (PARTITION li_low, PARTITION li_high);"
            ),
            format!("DROP INDEX {local_index};"),
        ),
        (
            format!("CREATE VIEW {view} AS SELECT id FROM {parent};"),
            format!("DROP VIEW {view};"),
        ),
        (
            format!("CREATE VIEW {next_view} AS SELECT id FROM {view};"),
            format!("DROP VIEW {next_view};"),
        ),
        (
            format!("CREATE TYPE {type_name} AUTHID CURRENT_USER AS OBJECT (id NUMBER);"),
            format!("DROP TYPE {type_name};"),
        ),
    ];
    let (selection, original_index, raw_type) = with_fixtures(&worker, &fixtures, || {
        let metadata = format!(
            "COMMENT ON TABLE {parent} IS 'owner''s fixture';\nCOMMENT ON COLUMN {parent}.label IS 'label comment';\nGRANT SELECT ON {parent} TO PUBLIC;\nGRANT UPDATE (label) ON {parent} TO PUBLIC;"
        );
        run(&worker, &metadata, 5)?;
        let objects = vec![
            test_object(&next_view, "VIEW"),
            test_object(&view, "VIEW"),
            test_object(&local_index, "INDEX"),
            test_object(&child, "TABLE"),
            test_object(&type_name, "TYPE"),
            test_object(&parent, "TABLE"),
        ];
        let selection = invoke(
            &worker,
            Task::DdlWithOptions {
                objects,
                options: DdlOptions {
                    omit_local_index_partitions: true,
                    ..DdlOptions::default()
                },
            },
        )?;
        Ok((
            ddl_text(&selection)?.to_owned(),
            ddl_tokens(&worker, test_object(&local_index, "INDEX"))?,
            ddl_tokens(&worker, test_object(&type_name, "TYPE"))?,
        ))
    })?;
    let tokens = significant_ddl_tokens(&selection);
    let position = |kind, name| {
        tokens
            .windows(4)
            .position(|span| span == [kind, "SQLTOOLS_TEST", ".", name])
            .ok_or("Creation statement was missing from schema extraction")
    };
    let parent_position = position("TABLE", &parent)?;
    assert!(parent_position < position("TABLE", &child)?);
    assert!(parent_position < position("INDEX", &local_index)?);
    assert!(parent_position < position("VIEW", &view)?);
    assert!(position("VIEW", &view)? < position("VIEW", &next_view)?);
    assert!(original_index.iter().any(|token| token == "LI_LOW"));
    assert!(tokens.iter().any(|token| token == "LOCAL"));
    assert!(!tokens.iter().any(|token| token == "LI_LOW"));
    assert!(
        raw_type
            .windows(2)
            .any(|window| window == ["AUTHID", "CURRENT_USER"])
    );
    assert!(
        tokens
            .windows(2)
            .any(|window| window == ["AUTHID", "CURRENT_USER"])
    );
    assert!(selection.contains("'owner''s fixture'") && selection.contains("'label comment'"));
    assert!(
        tokens
            .windows(3)
            .any(|window| window == ["GRANT", "SELECT", "ON"])
    );
    assert!(
        tokens
            .windows(4)
            .any(|window| window == ["GRANT", "UPDATE", "(", "LABEL"])
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn prepares_and_runs_constraint_trigger_and_package_administration() -> Result<(), Box<dyn Error>> {
    use ObjectAdministration::{Compile, Disable, Drop, Enable};

    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table = format!("ST_ADMIN_{suffix}");
    let constraint_prefix = format!("Check_{suffix}");
    let constraint = format!("{constraint_prefix}&Follow");
    let trigger = format!("ST_TRIGGER_{suffix}");
    let package = format!("ST_PACKAGE_{suffix}");
    let fixtures = [
        (
            format!(
                "CREATE TABLE {table} (amount NUMBER, CONSTRAINT \"{constraint}\" CHECK (amount >= 0));"
            ),
            format!("DROP TABLE {table} PURGE;"),
        ),
        (
            format!(
                "CREATE TRIGGER {trigger} BEFORE INSERT ON {table} FOR EACH ROW\nBEGIN NULL; END;\n/"
            ),
            format!("DROP TRIGGER {trigger};"),
        ),
        (
            format!("CREATE PACKAGE {package} AS FUNCTION get_amount RETURN NUMBER; END;\n/"),
            format!("DROP PACKAGE {package};"),
        ),
        (
            format!(
                "CREATE PACKAGE BODY {package} AS FUNCTION get_amount RETURN NUMBER IS\nBEGIN RETURN 1; END; END;\n/"
            ),
            format!("DROP PACKAGE BODY {package};"),
        ),
    ];
    let selected = || {
        vec![
            test_object(&trigger, "TRIGGER"),
            test_object(&constraint, "CONSTRAINT"),
        ]
    };
    let states = || -> Result<(String, String), Box<dyn Error>> {
        let events = run(&worker, &format!("SELECT
            (SELECT status FROM SYS.ALL_TRIGGERS WHERE owner = USER AND trigger_name = '{trigger}'),
            (SELECT status FROM SYS.ALL_CONSTRAINTS WHERE owner = USER AND constraint_name = ('{constraint_prefix}' || CHR(38) || 'Follow'))
            FROM SYS.DUAL;"), 5)?;
        let row = grid(&events)?
            .rows
            .first()
            .ok_or("Object states were absent")?;
        Ok((row[0].text().to_owned(), row[1].text().to_owned()))
    };
    let apply = |source| {
        invoke(
            &worker,
            Task::RunObjectAdministration {
                source,
                rows: 5,
                statistics: false,
            },
        )
    };
    let (untouched, disabled, enabled, dropped, body, substitution) =
        with_fixtures(&worker, &fixtures, || {
            invoke(&worker, Task::SetSubstitution(true))?;
            let disable = prepare_administration(&worker, Disable, selected())?;
            let untouched = states()?;
            let applied = apply(disable)?;
            let substitution = status(&applied)?.substitution;
            let disabled = states()?;
            let enable = prepare_administration(&worker, Enable, selected())?;
            apply(enable)?;
            let enabled = states()?;
            let compile = prepare_administration(
                &worker,
                Compile,
                vec![test_object(&package, "PACKAGE BODY")],
            )?;
            apply(compile)?;
            let body = run(
                &worker,
                &format!("SELECT {package}.get_amount() FROM SYS.DUAL;"),
                5,
            )?;
            let drop_constraint = prepare_administration(
                &worker,
                Drop,
                vec![test_object(&constraint, "CONSTRAINT")],
            )?;
            apply(drop_constraint)?;
            let dropped = states()?;
            let body = grid(&body)?
                .rows
                .first()
                .and_then(|row| row.first())
                .ok_or("Package return value was absent")?
                .text()
                .to_owned();
            Ok((untouched, disabled, enabled, dropped, body, substitution))
        })?;
    assert!(
        untouched.0 == "ENABLED" && untouched.1 == "ENABLED",
        "Drafting changed object state"
    );
    assert!(disabled.0 == "DISABLED" && disabled.1 == "DISABLED");
    assert!(enabled == untouched);
    assert!(dropped.0 == "ENABLED" && dropped.1 == "NULL");
    assert!(body == "1");
    assert!(
        substitution,
        "Object administration changed the worksheet DEFINE setting"
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn cancel_keeps_transaction_and_abandon_releases_it() -> Result<(), Box<dyn Error>> {
    let observer = connected_worker()?;
    run(&observer, "ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;", 5)?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table = format!("ST_ABANDON_{suffix}");
    let fixtures = [(
        format!("CREATE TABLE {table} (value NUMBER);"),
        format!("DROP TABLE {table} PURGE;"),
    )];
    let (kept, closed, count) = with_fixtures(&observer, &fixtures, || {
        let mut worker = connected_worker()?;
        let events = run(
            &worker,
            &format!(
                "INSERT INTO {table} (value) VALUES (7);\nSELECT LEVEL FROM SYS.DUAL CONNECT BY LEVEL <= 5;"
            ),
            1,
        )?;
        let info = status(&events)?;
        if !info.pending_transaction || info.cursors.is_empty() {
            return Err("Fixture did not open a cursor and pending transaction".into());
        }
        invoke(&worker, Task::SetSubstitution(true))?;

        let wait = Duration::from_secs(5);
        let pending = |worker: &Worker| -> Result<(), Box<dyn Error>> {
            if !worker.submit(
                worksheet("PROMPT &value\nPROMPT cannot execute after cancel", 1, 5),
                2,
            ) {
                return Err("Worker did not admit the test worksheet".into());
            }
            let (id, event) = worker.events.recv_timeout(wait)?;
            if id != 2 || !matches!(event, Event::Substitution { .. }) {
                return Err("Worker did not ask for the substitution variable".into());
            }
            Ok(())
        };
        pending(&worker)?;
        worker.cancel();
        let mut cancelled = false;
        let mut retained = false;
        loop {
            let (id, event) = worker.events.recv_timeout(wait)?;
            if id != 2 {
                return Err("Unexpected worksheet event".into());
            }
            match event {
                Event::Error { .. } => cancelled = true,
                Event::Status(info) => {
                    retained = info.connection.is_some()
                        && info.pending_transaction
                        && !info.cursors.is_empty();
                }
                Event::Finished => break,
                Event::Bindings(_) => {}
                _ => return Err("Cancelled worksheet emitted an unexpected event".into()),
            }
        }

        pending(&worker)?;
        worker.abandon(|| {})?;
        let replacement = run(&worker, "PROMPT replacement session", 1)?;
        let info = status(&replacement)?;
        let closed =
            info.connection.is_none() && !info.pending_transaction && info.cursors.is_empty();

        run(
            &observer,
            &format!("LOCK TABLE {table} IN EXCLUSIVE MODE WAIT 10;"),
            5,
        )?;
        let result = run(&observer, &format!("SELECT COUNT(*) FROM {table};"), 5);
        invoke(&observer, Task::Transaction(Transaction::Rollback))?;
        let count = grid(&result?)?
            .rows
            .first()
            .and_then(|row| row.first())
            .ok_or("Row count was absent")?
            .text()
            .to_owned();
        Ok((cancelled && retained, closed, count))
    })?;
    assert!(
        kept,
        "Normal cancellation lost the session, cursor, or transaction"
    );
    assert!(
        closed,
        "Abandon did not clear connection, cursor, and transaction state"
    );
    assert!(count == "0", "Abandoned insert was not rolled back");
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn worksheet_session() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let context = run(
        &worker,
        "SET DEFINE ON\nSELECT '&_USER', '&_CONNECT_IDENTIFIER', SYS_CONTEXT('USERENV', 'INSTANCE_NAME') FROM dual;\nSET DEFINE OFF",
        5,
    )?;
    let identity = &grid(&context)?.rows[0];
    assert_eq!(identity[0].text(), "SQLTOOLS_TEST");
    assert!(!identity[1].text().is_empty());
    assert_eq!(identity[1].text(), identity[2].text());

    let number = "12345678901234567890123456789012345678";
    assert!(worker.set_bind(
        "N".into(),
        Bind {
            kind: BindType::Number,
            text: Some(number.into()),
            length: None,
        }
    ));
    let result = run(
        &worker,
        "SELECT :n AS n, CAST(NULL AS VARCHAR2(10)) AS empty FROM dual",
        5,
    )?;
    assert!(grid(&result)?.rows[0] == [Cell::Number(number.into()), Cell::Null]);

    let first = run(
        &worker,
        "SELECT level AS n FROM dual CONNECT BY level <= 5 ORDER BY level",
        2,
    )?;
    let first = grid(&first)?;
    assert_eq!(first.rows.len(), 2);
    let cursor = first.more.ok_or("Expected another page")?;
    let rest = invoke(&worker, Task::Fetch { cursor, rows: 10 })?;
    let rest = grid(&rest)?;
    assert_eq!(rest.rows.len(), 3);
    assert_eq!(rest.rows[0][0].text(), "3");
    assert!(rest.more.is_none());

    let enabled = invoke(&worker, Task::DbmsOutput(true))
        .map_err(|error| format!("Enable DBMS_OUTPUT: {error}"))?;
    assert!(status(&enabled)?.dbms_output);
    let output = run(
        &worker,
        "VAR value NUMBER\nBEGIN\n :value := 42;\n DBMS_OUTPUT.PUT_LINE('worksheet output');\nEND;\n/\nPRINT value",
        5,
    )
    .map_err(|error| format!("Read worksheet DBMS_OUTPUT: {error}"))?;
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text) if text.contains("worksheet output")))
    );
    assert!(output.iter().any(|event| matches!(event, Event::Bindings(binds) if binds.iter().any(|(name, value)| name == "VALUE" && value.text.as_deref() == Some("42")))));
    let printed = grid(&output)?;
    assert!(printed.title == "PRINT VALUE" && printed.rows[0][0] == Cell::Number("42".into()));
    let output = run(
        &worker,
        "DECLARE payload VARCHAR2(32767);\n\
         BEGIN\n\
         FOR n IN 1..257 LOOP DBMS_OUTPUT.PUT_LINE('line-' || n); END LOOP;\n\
         FOR n IN 1..10 LOOP payload := payload || RPAD('x', 2000, 'x'); END LOOP;\n\
         DBMS_OUTPUT.PUT_LINE(payload);\n\
         END;\n/",
        5,
    )
    .map_err(|error| format!("Read long and batched DBMS_OUTPUT: {error}"))?;
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text)
        if text.lines().any(|line| line == "line-257"))),
        "DBMS_OUTPUT was missing the final numbered line"
    );
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text)
        if text.lines().any(|line| line.len() == 20_000 && line.bytes().all(|byte| byte == b'x')))),
        "DBMS_OUTPUT was missing the complete long line"
    );
    invoke(&worker, Task::DbmsOutput(false))
        .map_err(|error| format!("Disable DBMS_OUTPUT: {error}"))?;

    let lob = run(
        &worker,
        "SELECT TO_CLOB('Olá') AS c, TO_BLOB(HEXTORAW('FE80')) AS b FROM dual",
        5,
    )?;
    assert_eq!(grid(&lob)?.rows[0][0].text(), "Olá");
    assert_eq!(grid(&lob)?.rows[0][1].text(), "/oA=");

    let name =
        format!("ST_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]).to_ascii_uppercase();
    run(
        &worker,
        &format!("CREATE TABLE {name} (ID NUMBER PRIMARY KEY, LABEL VARCHAR2(100));"),
        5,
    )?;
    let write = run(
        &worker,
        &format!("INSERT INTO {name} VALUES (1, 'unsaved');"),
        5,
    )?;
    assert!(status(&write)?.pending_transaction);
    let alter_session = run(
        &worker,
        "ALTER SESSION SET CURRENT_SCHEMA = SQLTOOLS_TEST;",
        5,
    )?;
    assert!(status(&alter_session)?.pending_transaction);
    let rollback = run(&worker, "ROLLBACK /* keep the session */ WORK;", 5)?;
    assert!(!status(&rollback)?.pending_transaction);
    let result = run(&worker, &format!("SELECT COUNT(*) FROM {name};"), 5)?;
    assert_eq!(grid(&result)?.rows[0][0].text(), "0");

    let objects = invoke(
        &worker,
        Task::Objects {
            schema: "SQLTOOLS_TEST".into(),
            filter: name.clone(),
            kind: "TABLE".into(),
        },
    )?;
    let object = objects
        .into_iter()
        .find_map(|event| match event {
            Event::Objects(objects) => objects.into_iter().find(|object| object.name == name),
            _ => None,
        })
        .ok_or("Test table was absent from the object list")?;
    let details = invoke(&worker, Task::Describe(object.clone()))?;
    assert!(details.iter().any(|event| matches!(event, Event::Object(details) if details.sections.iter().any(|section| section.title == "Columns" && section.rows.len() == 2))));
    let ddl = invoke(&worker, Task::Ddl(vec![object.clone()]))?;
    assert!(
        ddl.iter()
            .any(|event| matches!(event, Event::Ddl { text, .. } if text.contains(&name)))
    );
    let plan = invoke(&worker, Task::Explain(format!("SELECT LABEL FROM {name}")))
        .map_err(|error| format!("Explain execution plan: {error}"))?;
    assert!(
        plan.iter()
            .any(|event| matches!(event, Event::Plan(plan) if !plan.rows.is_empty()))
    );
    let (nodes, truncated) = plan
        .iter()
        .find_map(|event| match event {
            Event::PlanTree { nodes, truncated } => Some((nodes, truncated)),
            _ => None,
        })
        .ok_or("Explain plan tree was absent")?;
    assert!(!truncated);
    assert!(
        nodes
            .iter()
            .any(|node| node.parent_id.is_none() && node.operation == "SELECT STATEMENT")
    );
    assert!(nodes.iter().any(|node| {
        node.object_name.as_deref() == Some(name.as_str())
            && node.parent_id.is_some_and(|parent| {
                nodes
                    .iter()
                    .any(|candidate| candidate.id == parent && candidate.id < node.id)
            })
    }));
    let transformation = invoke(&worker, Task::TransformTable(object))?;
    assert!(
        transformation
            .iter()
            .any(|event| matches!(event, Event::Ddl { text, .. }
        if text.contains("RENAME TO \"SQLTOOLS_BAK_") && text.contains("INSERT INTO")
        && text.contains(&name)))
    );

    invoke(&worker, Task::Transaction(Transaction::Rollback))?;
    run(&worker, &format!("DROP TABLE {name} PURGE;"), 5)?;
    nested_table_ddl(&worker)
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn browser_lists_table_and_index_partitions() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_PART_{suffix}");
    let index_name = format!("ST_PART_IDX_{suffix}");
    let fixtures = [
        (
            format!(
                "CREATE TABLE {table_name} (id NUMBER, region VARCHAR2(8))
                 PARTITION BY RANGE (id) SUBPARTITION BY LIST (region)
                 (PARTITION P_LOW VALUES LESS THAN (100)
                    (SUBPARTITION P_LOW_N VALUES ('N'), SUBPARTITION P_LOW_OTHER VALUES (DEFAULT)),
                  PARTITION P_HIGH VALUES LESS THAN (MAXVALUE)
                    (SUBPARTITION P_HIGH_N VALUES ('N'), SUBPARTITION P_HIGH_OTHER VALUES (DEFAULT)));"
            ),
            format!("DROP TABLE {table_name} PURGE;"),
        ),
        (
            format!("CREATE INDEX {index_name} ON {table_name}(id) LOCAL;"),
            format!("DROP INDEX {index_name};"),
        ),
    ];
    let (table, index) = with_fixtures(&worker, &fixtures, || {
        let table = describe(&worker, test_object(&table_name, "TABLE"))
            .map_err(|error| format!("Describe partitioned table: {error}"))?;
        let index = describe(&worker, test_object(&index_name, "INDEX"))
            .map_err(|error| format!("Describe partitioned index: {error}"))?;
        Ok((table, index))
    })?;

    assert!(
        table
            .properties
            .iter()
            .any(|(field, value)| { field == "TABLE_NAME" && value.text() == table_name })
    );
    for property in ["TABLESPACE_NAME", "PCT_FREE", "NESTED", "PARTITIONED"] {
        assert!(table.properties.iter().any(|(field, _)| field == property));
    }
    assert!(
        index
            .properties
            .iter()
            .any(|(field, value)| { field == "INDEX_NAME" && value.text() == index_name })
    );

    let partitioning = section(&table, "Partitioning")?;
    assert!(partitioning.rows[0][column(partitioning, "PARTITIONING_TYPE")?].text() == "RANGE");
    assert!(partitioning.rows[0][column(partitioning, "SUBPARTITIONING_TYPE")?].text() == "LIST");
    let partitioning = section(&index, "Partitioning")?;
    assert!(partitioning.rows[0][column(partitioning, "LOCALITY")?].text() == "LOCAL");

    for details in [&table, &index] {
        let partitions = section(details, "Partitions")?;
        let child = section(details, "Subpartitions")?;
        let parent_name = column(partitions, "PARTITION_NAME")?;
        let child_parent = column(child, "PARTITION_NAME")?;
        let child_name = column(child, "SUBPARTITION_NAME")?;
        assert_eq!(partitions.rows.len(), 2);
        assert_eq!(child.rows.len(), 4);
        for parent in &partitions.rows {
            assert_eq!(
                child
                    .rows
                    .iter()
                    .filter(|row| row[child_parent] == parent[parent_name]
                        && row[child_name] != Cell::Null)
                    .count(),
                2
            );
        }
    }
    let partitions = section(&table, "Partitions")?;
    let high_value = column(partitions, "HIGH_VALUE")?;
    assert!(
        partitions
            .rows
            .iter()
            .any(|row| row[high_value].text().contains("MAXVALUE"))
    );
    for (title, expected) in [("Partition Key", "ID"), ("Subpartition Key", "REGION")] {
        let key = section(&table, title)?;
        let name = column(key, "COLUMN_NAME")?;
        assert!(
            key.rows
                .first()
                .is_some_and(|row| row[name].text() == expected)
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn browser_resolves_remote_synonym_from_local_catalog() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let synonym = format!("ST_SYN_{suffix}");
    let link = format!("ST_HIDDEN_{suffix}.INVALID");
    let fixtures = [(
        format!("CREATE SYNONYM {synonym} FOR REMOTE_OWNER.REMOTE_TABLE@{link};"),
        format!("DROP SYNONYM {synonym};"),
    )];
    let details = with_fixtures(&worker, &fixtures, || {
        describe(&worker, test_object(&synonym, "SYNONYM"))
            .map_err(|error| format!("Describe remote synonym: {error}").into())
    })?;
    let target = section(&details, "Target")?;
    assert_eq!(target.rows.len(), 1);
    assert!(target.rows[0][column(target, "DB_LINK")?].text() == link);
    let dependencies = section(&details, "Dependencies")?;
    let owner = column(dependencies, "REFERENCED_OWNER")?;
    let name = column(dependencies, "REFERENCED_NAME")?;
    let link_column = column(dependencies, "REFERENCED_LINK_NAME")?;
    assert_eq!(
        dependencies
            .rows
            .iter()
            .filter(|row| row[owner].text() == "REMOTE_OWNER"
                && row[name].text() == "REMOTE_TABLE"
                && row[link_column].text() == link)
            .count(),
        1
    );
    assert!(section(&details, "References")?.rows.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn browser_keeps_package_overloads_and_argument_metadata() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let package = format!("ST_PKG_{suffix}");
    let fixtures = [(
        format!(
            "CREATE PACKAGE {package} AUTHID CURRENT_USER AS
               PROCEDURE ping;
               FUNCTION pick(value NUMBER, step NUMBER DEFAULT 1) RETURN NUMBER;
               FUNCTION pick(value VARCHAR2) RETURN VARCHAR2;
               PROCEDURE fill(value OUT NUMBER);
             END;\n/"
        ),
        format!("DROP PACKAGE {package};"),
    )];
    let details = with_fixtures(&worker, &fixtures, || {
        describe(&worker, test_object(&package, "PACKAGE"))
            .map_err(|error| format!("Describe overloaded package: {error}").into())
    })?;
    assert!(
        details
            .properties
            .iter()
            .any(|(field, value)| { field == "AUTHID" && value.text() == "CURRENT_USER" })
    );
    assert!(
        details
            .package_members
            .iter()
            .any(|member| member.name == "PING" && member.arguments.is_empty())
    );
    let overloads: Vec<_> = details
        .package_members
        .iter()
        .filter(|member| member.name == "PICK")
        .collect();
    assert_eq!(overloads.len(), 2);
    assert_ne!(overloads[0].subprogram_id, overloads[1].subprogram_id);
    assert!(overloads.iter().all(|member| member.overload.is_some()));
    for data_type in ["NUMBER", "VARCHAR2"] {
        assert!(
            overloads
                .iter()
                .any(|member| member.arguments.iter().any(|argument| {
                    argument.position == 0
                        && argument.name.is_none()
                        && argument.data_type == data_type
                }))
        );
    }
    assert!(overloads.iter().any(|member| {
        member
            .arguments
            .iter()
            .any(|argument| argument.name.as_deref() == Some("STEP") && argument.defaulted)
    }));
    assert!(details.package_members.iter().any(|member| {
        member.name == "FILL"
            && member
                .arguments
                .iter()
                .any(|argument| argument.direction == "OUT")
    }));
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn browser_and_ddl_preserve_clob_cache_storage() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_CLOB_{suffix}");
    let fixtures = [(
        format!("CREATE TABLE {table_name} (id NUMBER, notes CLOB) LOB (notes) STORE AS (CACHE);"),
        format!("DROP TABLE {table_name} PURGE;"),
    )];
    let (details, ddl) = with_fixtures(&worker, &fixtures, || {
        let table = test_object(&table_name, "TABLE");
        Ok((
            describe(&worker, table.clone())
                .map_err(|error| format!("Describe CLOB fixture: {error}"))?,
            ddl_tokens(&worker, table)
                .map_err(|error| format!("Extract CLOB table DDL: {error}"))?,
        ))
    })?;
    let storage = section(&details, "LOB Storage")?;
    let name = column(storage, "COLUMN_NAME")?;
    let cache = column(storage, "CACHE")?;
    assert!(
        storage
            .rows
            .iter()
            .any(|row| row[name].text() == "NOTES" && row[cache].text() == "YES")
    );
    let clause = ddl
        .windows(4)
        .position(|clause| clause == ["LOB", "(", "NOTES", ")"])
        .ok_or("LOB storage clause for NOTES was absent")?;
    assert!(
        ddl[clause + 4..].iter().any(|token| token == "CACHE"),
        "LOB CACHE clause was absent"
    );
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn browser_shows_external_table_and_file_locations() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_EXT_{suffix}");
    let directory = std::env::var("SQLTOOLS_TEST_EXT_DIRECTORY")?;
    let directory_sql = oracledb::enquote_name(&directory, false)?;
    let fixtures = [(
        format!(
            "CREATE TABLE {table_name} (label VARCHAR2(100))
             ORGANIZATION EXTERNAL (TYPE ORACLE_LOADER DEFAULT DIRECTORY {directory_sql}
                 ACCESS PARAMETERS (RECORDS DELIMITED BY NEWLINE NOLOGFILE NOBADFILE NODISCARDFILE)
                 LOCATION ({directory_sql}:'left.csv', {directory_sql}:'right.csv'))
             REJECT LIMIT 2;"
        ),
        format!("DROP TABLE {table_name} PURGE;"),
    )];
    let (details, ddl) = with_fixtures(&worker, &fixtures, || {
        let table = test_object(&table_name, "TABLE");
        let details = describe(&worker, table.clone())
            .map_err(|error| format!("Describe external table: {error}"))?;
        let ddl = ddl_tokens(&worker, table)
            .map_err(|error| format!("Extract external table DDL: {error}"))?;
        Ok((details, ddl))
    })?;

    assert!(
        details
            .properties
            .iter()
            .any(|(field, value)| { field == "EXTERNAL" && value.text() == "YES" })
    );
    let metadata = section(&details, "External Table")?;
    assert!(metadata.rows[0][column(metadata, "TYPE_NAME")?].text() == "ORACLE_LOADER");
    assert!(metadata.rows[0][column(metadata, "DEFAULT_DIRECTORY_NAME")?].text() == directory);
    assert!(metadata.rows[0][column(metadata, "REJECT_LIMIT")?].text() == "2");
    let access = &metadata.rows[0][column(metadata, "ACCESS_PARAMETERS")?];
    let access = access.text().to_ascii_uppercase();
    assert!(access.split_whitespace().any(|token| token == "NEWLINE"));
    let locations = section(&details, "External Locations")?;
    let name = column(locations, "LOCATION")?;
    let source_directory = column(locations, "DIRECTORY_NAME")?;
    assert_eq!(locations.rows.len(), 2);
    for file in ["left.csv", "right.csv"] {
        assert!(
            locations.rows.iter().any(|row| {
                row[name].text() == file && row[source_directory].text() == directory
            })
        );
        assert!(
            ddl.iter()
                .any(|token| token == &format!("'{}'", file.to_ascii_uppercase()))
        );
    }
    assert!(
        ddl.windows(2)
            .any(|clause| clause == ["ORGANIZATION", "EXTERNAL"])
    );
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn object_browser_falls_back_to_the_accessible_catalog() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_CATALOG_{suffix}");
    let fixtures = [(
        format!("CREATE TABLE {table_name} (value NUMBER);"),
        format!("DROP TABLE {table_name} PURGE;"),
    )];
    let (listed, details) = with_fixtures(&worker, &fixtures, || {
        run(&worker, "SET ROLE NONE;", 5)?;
        for sql in [
            "SELECT 1 FROM SYS.DBA_OBJECTS WHERE ROWNUM = 1;",
            "SELECT 1 FROM SYS.DBA_TABLES WHERE ROWNUM = 1;",
        ] {
            let denied = run(&worker, sql, 5).is_err_and(|error| {
                let message = error.to_string();
                message.contains("ORA-00942") || message.contains("ORA-01031")
            });
            if !denied {
                return Err("The catalog fixture user still had DBA catalog access".into());
            }
        }
        let listed = invoke(
            &worker,
            Task::Objects {
                schema: "SQLTOOLS_TEST".into(),
                filter: table_name.clone(),
                kind: "TABLE".into(),
            },
        )
        .map_err(|error| format!("List objects without DBA catalog privileges: {error}"))?;
        let details = describe(&worker, test_object(&table_name, "TABLE"))
            .map_err(|error| format!("Describe objects without DBA catalog privileges: {error}"))?;
        Ok((listed, details))
    })?;
    assert!(
        listed
            .iter()
            .any(|event| matches!(event, Event::Objects(objects)
        if objects.iter().any(|object| object.name == table_name)))
    );
    assert!(
        details
            .properties
            .iter()
            .any(|(field, value)| { field == "TABLE_NAME" && value.text() == table_name })
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn column_completion_matches_description_and_refreshes_after_ddl() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table = format!("ST_COLUMNS_{suffix}");
    let fixtures = [(
        format!(
            "CREATE TABLE {table} (first_visible NUMBER, \"MiXeD\" NUMBER, invisible_note NUMBER INVISIBLE);"
        ),
        format!("DROP TABLE {table} PURGE;"),
    )];
    let object = test_object(&table, "TABLE");
    let (initial, details, refreshed) = with_fixtures(&worker, &fixtures, || {
        let initial = object_columns(&worker, &object)?;
        let details = describe(&worker, object.clone())?;
        run(
            &worker,
            &format!("ALTER TABLE {table} ADD (last_visible NUMBER);"),
            5,
        )?;
        let refreshed = object_columns(&worker, &object)?;
        Ok((initial, details, refreshed))
    })?;
    let columns = section(&details, "Columns")?;
    let name = column(columns, "COLUMN_NAME")?;
    let names: Vec<_> = columns.rows.iter().map(|row| row[name].text()).collect();
    assert!(
        initial == ["FIRST_VISIBLE", "MiXeD", "INVISIBLE_NOTE"],
        "Completion should return visible and user-defined invisible names in catalog order"
    );
    assert!(
        initial == names,
        "Completion and description column orders differ"
    );
    assert!(
        refreshed == ["FIRST_VISIBLE", "MiXeD", "LAST_VISIBLE", "INVISIBLE_NOTE"],
        "Completion should include a newly added column before invisible columns"
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn worker_resolves_quoted_names_private_synonyms_and_cached_targets() -> Result<(), Box<dyn Error>>
{
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let mixed = format!("St_Mixed_{suffix}");
    let plain = mixed.to_ascii_uppercase();
    let mixed_sql = oracledb::enquote_name(&mixed, false)?;
    let first_synonym = format!("ST_FIRST_{suffix}");
    let second_synonym = format!("ST_SECOND_{suffix}");
    let link = format!("ST_LINK_{suffix}.INVALID");
    let remote_synonym = format!("ST_REMOTE_{suffix}");
    let missing_synonym = format!("ST_MISSING_{suffix}");
    let missing_table = format!("ST_ABSENT_{suffix}");
    let cycle_a = format!("ST_CYCLE_A_{suffix}");
    let cycle_b = format!("ST_CYCLE_B_{suffix}");
    let fixtures = [
        (
            format!("CREATE TABLE {plain} (value NUMBER);"),
            format!("DROP TABLE {plain} PURGE;"),
        ),
        (
            format!("CREATE TABLE {mixed_sql} (value NUMBER);"),
            format!("DROP TABLE {mixed_sql} PURGE;"),
        ),
        (
            format!("CREATE SYNONYM {first_synonym} FOR {mixed_sql};"),
            format!("DROP SYNONYM {first_synonym};"),
        ),
        (
            format!("CREATE SYNONYM {second_synonym} FOR {first_synonym};"),
            format!("DROP SYNONYM {second_synonym};"),
        ),
        (
            format!("CREATE SYNONYM {remote_synonym} FOR REMOTE_OWNER.REMOTE_TABLE@{link};"),
            format!("DROP SYNONYM {remote_synonym};"),
        ),
        (
            format!("CREATE SYNONYM {missing_synonym} FOR {missing_table};"),
            format!("DROP SYNONYM {missing_synonym};"),
        ),
        (
            format!("CREATE SYNONYM {cycle_a} FOR {cycle_b};"),
            format!("DROP SYNONYM {cycle_a};"),
        ),
        (
            format!("CREATE SYNONYM {cycle_b} FOR {cycle_a};"),
            format!("DROP SYNONYM {cycle_b};"),
        ),
    ];
    let input = |text: &str, quoted| Identifier {
        text: text.into(),
        quoted,
    };
    let requested = |owner, text: &str, quoted| ObjectName {
        owner,
        name: input(text, quoted),
    };
    let (unquoted, quoted, wrong_case, wrong_owner, chain, retargeted, remote, missing, cycle) =
        with_fixtures(&worker, &fixtures, || {
            run(
                &worker,
                "ALTER SESSION SET NLS_COMP = LINGUISTIC;\nALTER SESSION SET NLS_SORT = BINARY_CI;",
                5,
            )?;
            let unquoted = resolve_name(&worker, requested(None, &mixed, false))?;
            let quoted = resolve_name(
                &worker,
                requested(Some(input("sqltools_test", false)), &mixed, true),
            )?;
            let wrong_case =
                resolve_name(&worker, requested(None, &mixed.to_ascii_lowercase(), true))?;
            let wrong_owner = resolve_name(
                &worker,
                requested(Some(input("sqltools_test", true)), &mixed, true),
            )?;
            let chain_request = requested(None, &second_synonym, false);
            let chain = resolve_name(&worker, chain_request.clone())?;
            run(
                &worker,
                &format!("CREATE OR REPLACE SYNONYM {first_synonym} FOR {plain};"),
                5,
            )?;
            let retargeted = resolve_name(&worker, chain_request)?;
            let remote = resolve_name(&worker, requested(None, &remote_synonym, false))?;
            let missing = resolve_name(&worker, requested(None, &missing_synonym, false))?;
            let cycle = resolve_name(&worker, requested(None, &cycle_a, false))?;
            Ok((
                unquoted,
                quoted,
                wrong_case,
                wrong_owner,
                chain,
                retargeted,
                remote,
                missing,
                cycle,
            ))
        })?;
    for (result, expected) in [(unquoted, &plain), (quoted, &mixed)] {
        assert!(matches!(result, Some(result) if result.synonyms.is_empty()
            && matches!(&result.target, ResolvedTarget::Local(object) if object.name == *expected)));
    }
    assert!(wrong_case.is_none());
    assert!(wrong_owner.is_none());
    let chain = chain.ok_or("The private synonym chain did not resolve")?;
    assert_eq!(chain.synonyms.len(), 2);
    assert!(chain.synonyms[0].name == second_synonym && chain.synonyms[1].name == first_synonym);
    assert!(matches!(chain.target, ResolvedTarget::Local(object) if object.name == mixed));
    assert!(
        matches!(retargeted, Some(result) if matches!(&result.target,
        ResolvedTarget::Local(object) if object.name == plain))
    );
    assert!(matches!(remote, Some(result) if matches!(&result.target,
        ResolvedTarget::Remote { owner: Some(owner), name, link: target_link }
        if owner == "REMOTE_OWNER" && name == "REMOTE_TABLE" && target_link == &link)));
    assert!(matches!(missing, Some(result) if matches!(&result.target,
        ResolvedTarget::Missing { name, .. } if name == &missing_table)));
    assert!(matches!(cycle, Some(result) if result.synonyms.len() == 2
        && matches!(result.target, ResolvedTarget::Cycle)));
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn worker_resolves_public_synonyms_only_without_an_explicit_schema() -> Result<(), Box<dyn Error>> {
    let worker = connected_worker()?;
    let name = Identifier {
        text: "dual".into(),
        quoted: false,
    };
    let public = resolve_name(
        &worker,
        ObjectName {
            owner: None,
            name: name.clone(),
        },
    )?
    .ok_or("The standard public synonym did not resolve")?;
    assert!(
        public
            .synonyms
            .iter()
            .any(|alias| alias.owner == "PUBLIC" && alias.name == "DUAL")
    );
    assert!(
        matches!(public.target, ResolvedTarget::Local(object) if object.owner == "SYS" && object.name == "DUAL")
    );
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let alias = format!("ST_PUBLIC_{suffix}");
    let fixtures = [(
        format!("CREATE SYNONYM {alias} FOR DUAL;"),
        format!("DROP SYNONYM {alias};"),
    )];
    let private_to_public = with_fixtures(&worker, &fixtures, || {
        resolve_name(
            &worker,
            ObjectName {
                owner: None,
                name: Identifier {
                    text: alias.clone(),
                    quoted: false,
                },
            },
        )
    })?
    .ok_or("Private synonym referring to a public synonym was absent")?;
    assert_eq!(private_to_public.synonyms.len(), 2);
    assert!(
        private_to_public.synonyms[0].name == alias
            && private_to_public.synonyms[1].owner == "PUBLIC"
    );
    assert!(
        matches!(private_to_public.target, ResolvedTarget::Local(object)
        if object.owner == "SYS" && object.name == "DUAL")
    );
    let explicit = resolve_name(
        &worker,
        ObjectName {
            owner: Some(Identifier {
                text: "SQLTOOLS_TEST".into(),
                quoted: false,
            }),
            name: name.clone(),
        },
    )?;
    assert!(explicit.is_none());
    run(&worker, "ALTER SESSION SET CURRENT_SCHEMA = SYS;", 5)?;
    let direct = resolve_name(&worker, ObjectName { owner: None, name })?
        .ok_or("The current schema table did not resolve")?;
    assert!(direct.synonyms.is_empty());
    assert!(
        matches!(direct.target, ResolvedTarget::Local(object) if object.owner == "SYS" && object.name == "DUAL")
    );
    Ok(())
}

#[test]
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn recycle_bin_sums_partition_segments_once_for_each_table_and_index() -> Result<(), Box<dyn Error>>
{
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_BIN_{suffix}");
    let index_name = format!("ST_BIN_IDX_{suffix}");
    let region_index_name = format!("ST_BIN_REGION_{suffix}");
    let fixtures = [(
        format!(
            "CREATE TABLE {table_name} (id NUMBER, region VARCHAR2(8))
             PARTITION BY RANGE (id) SUBPARTITION BY LIST (region)
             (PARTITION P_LOW VALUES LESS THAN (100)
                 (SUBPARTITION P_LOW_N VALUES ('N'), SUBPARTITION P_LOW_OTHER VALUES (DEFAULT)),
              PARTITION P_HIGH VALUES LESS THAN (MAXVALUE)
                 (SUBPARTITION P_HIGH_N VALUES ('N'), SUBPARTITION P_HIGH_OTHER VALUES (DEFAULT)));"
        ),
        format!(
            "BEGIN
                BEGIN
                    EXECUTE IMMEDIATE 'DROP TABLE {table_name} PURGE';
                EXCEPTION WHEN OTHERS THEN
                    IF SQLCODE <> -942 THEN RAISE; END IF;
                END;
                BEGIN
                    EXECUTE IMMEDIATE 'PURGE TABLE {table_name}';
                EXCEPTION WHEN OTHERS THEN
                    IF SQLCODE <> -38307 THEN RAISE; END IF;
                END;
             END;\n/"
        ),
    )];
    let (expected, catalog, browser) = with_fixtures(&worker, &fixtures, || {
        run(&worker, "ALTER SESSION SET RECYCLEBIN = ON;", 5)?;
        run(
            &worker,
            &format!(
                "CREATE INDEX {index_name} ON {table_name}(id) LOCAL;\n
                 CREATE INDEX {region_index_name} ON {table_name}(region) LOCAL;"
            ),
            5,
        )?;
        run(
            &worker,
            &format!(
                "INSERT ALL INTO {table_name} VALUES (1, 'N') INTO {table_name} VALUES (1, 'S')
                     INTO {table_name} VALUES (200, 'N') INTO {table_name} VALUES (200, 'S')
                 SELECT 1 FROM dual;"
            ),
            5,
        )?;
        let expected = run(
            &worker,
            &format!(
                "SELECT segment_name, SUM(blocks) FROM SYS.USER_SEGMENTS
                 WHERE segment_name IN ('{table_name}', '{index_name}', '{region_index_name}') GROUP BY segment_name;"
            ),
            5,
        )?;
        run(&worker, &format!("DROP TABLE {table_name};"), 5)?;
        let catalog = run(
            &worker,
            &format!(
                "SELECT object_name FROM SYS.USER_RECYCLEBIN WHERE base_object IN (
                     SELECT base_object FROM SYS.USER_RECYCLEBIN WHERE type = 'TABLE'
                     AND original_name = '{table_name}'
                 );"
            ),
            30,
        )?;
        let browser = invoke(&worker, Task::RecycleBin)
            .map_err(|error| format!("Load grouped recycle bin: {error}"))?;
        Ok((expected, catalog, browser))
    })?;
    let expected = grid(&expected)?;
    let catalog = grid(&catalog)?;
    let browser = grid(&browser)?;
    let blocks = column(browser, "SPACE_BLOCKS")?;
    let original = column(browser, "ORIGINAL_NAME")?;
    let object = column(browser, "OBJECT_NAME")?;
    assert_eq!(expected.rows.len(), 3);
    assert!(
        catalog.rows.len() > 3,
        "Fixture failed to recycle partition segments"
    );
    let relevant: Vec<_> = browser
        .rows
        .iter()
        .filter(|row| catalog.rows.iter().any(|entry| entry[0] == row[object]))
        .collect();
    assert_eq!(
        relevant.len(),
        3,
        "Recycle bin must display each table and index once"
    );
    for row in relevant {
        let baseline = expected
            .rows
            .iter()
            .find(|segment| segment[0] == row[original])
            .ok_or("Recycle bin did not preserve a base object's original name")?;
        let expected_blocks: u64 = baseline[1].text().parse()?;
        let actual_blocks: u64 = row[blocks].text().parse()?;
        assert!(
            expected_blocks > 0,
            "Fixture did not allocate segment blocks"
        );
        assert_eq!(
            actual_blocks, expected_blocks,
            "Partition block count differed from allocated segments"
        );
    }
    Ok(())
}

fn nested_table_ddl(worker: &Worker) -> Result<(), Box<dyn Error>> {
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let address = format!("ST_ADDRESS_{suffix}");
    let collection = format!("ST_ADDRESSES_{suffix}");
    let companies = format!("ST_COMPANIES_{suffix}");
    let storage = format!("ST_OFFICES_{suffix}");
    let fixtures = [
        (
            format!(
                "CREATE TYPE {address} AS OBJECT (street VARCHAR2(100), city VARCHAR2(50), zip_code NUMBER);\n/"
            ),
            format!("DROP TYPE {address};"),
        ),
        (
            format!("CREATE TYPE {collection} AS TABLE OF {address};\n/"),
            format!("DROP TYPE {collection};"),
        ),
        (
            format!(
                "CREATE TABLE {companies} (id NUMBER, company_name VARCHAR2(50), offices {collection})\nNESTED TABLE offices STORE AS {storage};"
            ),
            format!("DROP TABLE {companies} PURGE;"),
        ),
    ];
    let (details, address_details, collection_details, address_ddl, table_ddl, refused) =
        with_fixtures(worker, &fixtures, || {
            let table = test_object(&companies, "TABLE");
            let address_type = test_object(&address, "TYPE");
            let details = describe(worker, table.clone())
                .map_err(|error| format!("Describe nested table fixture: {error}"))?;
            let address_details = describe(worker, address_type.clone())
                .map_err(|error| format!("Describe address object type: {error}"))?;
            let collection_details = describe(worker, test_object(&collection, "TYPE"))
                .map_err(|error| format!("Describe address collection type: {error}"))?;
            let address_ddl = ddl_tokens(worker, address_type)
                .map_err(|error| format!("Extract address type specification: {error}"))?;
            let table_ddl = ddl_tokens(worker, table.clone())
                .map_err(|error| format!("Extract nested table DDL: {error}"))?;
            let refused = invoke(worker, Task::TransformTable(table))
                .is_err_and(|error| error.to_string().contains("nested table columns"));
            Ok((
                details,
                address_details,
                collection_details,
                address_ddl,
                table_ddl,
                refused,
            ))
        })?;
    let nested_storage = section(&details, "Nested Table Storage")?;
    assert!(nested_storage.rows.first().is_some_and(|row| {
        row[0].text() == "OFFICES" && row[1].text() == storage && row[3].text() == collection
    }));
    let attributes = section(&address_details, "Type Attributes")?;
    let attribute_name = column(attributes, "ATTR_NAME")?;
    assert_eq!(attributes.rows.len(), 3);
    assert!(
        attributes
            .rows
            .iter()
            .any(|row| row[attribute_name].text() == "STREET")
    );
    let collection_element = section(&collection_details, "Collection Element")?;
    let element = column(collection_element, "ELEM_TYPE_NAME")?;
    assert!(
        collection_element
            .rows
            .first()
            .is_some_and(|row| row[element].text() == address)
    );
    assert!(
        address_ddl.contains(&address),
        "Address type name was absent"
    );
    assert!(
        address_ddl
            .windows(2)
            .any(|clause| clause == ["AS", "OBJECT"]),
        "Address type specification was absent"
    );
    assert!(
        table_ddl.contains(&companies),
        "Parent table name was absent"
    );
    assert!(
        table_ddl.contains(&collection),
        "Collection type name was absent"
    );
    let nested_clause = table_ddl
        .windows(3)
        .position(|clause| clause == ["NESTED", "TABLE", "OFFICES"])
        .ok_or("NESTED TABLE clause for OFFICES was absent")?;
    let nested_clause = &table_ddl[nested_clause + 3..];
    let store_clause = nested_clause
        .windows(2)
        .position(|clause| clause == ["STORE", "AS"])
        .ok_or("STORE AS clause for OFFICES was absent")?;
    let store_target = &nested_clause[store_clause + 2..];
    assert!(
        store_target.first() == Some(&storage)
            || matches!(store_target, [_, dot, name, ..] if dot == "." && name == &storage),
        "STORE AS targeted a different storage table"
    );
    assert!(
        refused,
        "Rebuild draft accepted a table with nested storage"
    );
    Ok(())
}
