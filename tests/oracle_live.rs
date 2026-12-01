use std::{error::Error, time::Duration};

use sqltools_rust::oracle::{
    Bind, BindType, Cell, Credentials, Event, Grid, Profile, SessionInfo, Task, Transaction, Worker,
};
use zeroize::Zeroizing;

fn invoke(worker: &Worker, task: Task) -> Result<Vec<Event>, Box<dyn Error>> {
    assert!(worker.submit(task, 1));
    let mut events = Vec::new();
    loop {
        let (id, event) = worker.events.recv_timeout(Duration::from_secs(60))?;
        assert_eq!(id, 1);
        match event {
            Event::Finished => return Ok(events),
            Event::Error { line, message } => {
                return Err(format!("Worksheet line {line:?}: {message}").into());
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
    }
}

fn grid(events: &[Event]) -> Result<&Grid, Box<dyn Error>> {
    events
        .iter()
        .find_map(|event| match event {
            Event::Grid(grid) => Some(grid),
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

#[test]
fn substitution_resumes_same_script_and_cancellation_releases_the_worker()
-> Result<(), Box<dyn Error>> {
    let worker = Worker::start(|| {})?;
    let state = invoke(&worker, Task::SetSubstitution(true))?;
    assert!(status(&state)?.substitution);
    assert!(!worker.provide_substitution(String::new()));

    let source = "PROMPT &value / &value\nPROMPT &&alias.. &alias\nPROMPT Stop at &next\nPROMPT must not run";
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
                assert_eq!(line, Some(22));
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
            ("NEXT".into(), 22)
        ]
    );
    assert_eq!(output, ["first / ", "remembered. remembered"]);
    assert!(cancelled);
    let next = run(&worker, "PROMPT &alias", 5)?;
    assert!(
        next.iter()
            .any(|event| matches!(event, Event::Output(text) if text == "remembered"))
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
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn worksheet_session() -> Result<(), Box<dyn Error>> {
    let port = std::env::var("SQLTOOLS_TEST_PORT")?.parse()?;
    let password = Zeroizing::new(std::env::var("SQLTOOLS_TEST_PASSWORD")?);
    let profile = Profile {
        username: "SQLTOOLS_TEST".into(),
        host: "127.0.0.1".into(),
        port,
        ..Default::default()
    };
    let worker = Worker::start(|| {})?;
    let session = invoke(
        &worker,
        Task::Connect {
            credentials: Credentials { profile, password },
            timeout: 20,
            dbms_output: false,
        },
    )?;
    assert_eq!(status(&session)?.schema, "SQLTOOLS_TEST");

    let number = "12345678901234567890123456789012345678";
    assert!(worker.set_bind(
        "N".into(),
        Bind {
            kind: BindType::Number,
            text: Some(number.into())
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

    let enabled = invoke(&worker, Task::DbmsOutput(true))?;
    assert!(status(&enabled)?.dbms_output);
    let output = run(
        &worker,
        "VAR value NUMBER\nBEGIN\n :value := 42;\n DBMS_OUTPUT.PUT_LINE('worksheet output');\nEND;\n/\nPRINT value",
        5,
    )?;
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text) if text.contains("worksheet output")))
    );
    assert!(output.iter().any(|event| matches!(event, Event::Bindings(binds) if binds.iter().any(|(name, value)| name == "VALUE" && value.text.as_deref() == Some("42")))));
    let output = run(
        &worker,
        "DECLARE payload VARCHAR2(32767);\n\
         BEGIN\n\
         FOR n IN 1..257 LOOP DBMS_OUTPUT.PUT_LINE('line-' || n); END LOOP;\n\
         FOR n IN 1..10 LOOP payload := payload || RPAD('x', 2000, 'x'); END LOOP;\n\
         DBMS_OUTPUT.PUT_LINE(payload);\n\
         END;\n/",
        5,
    )?;
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text)
        if text.lines().any(|line| line == "line-257")))
    );
    assert!(
        output
            .iter()
            .any(|event| matches!(event, Event::Output(text)
        if text.lines().any(|line| line.len() == 20_000 && line.bytes().all(|byte| byte == b'x'))))
    );
    invoke(&worker, Task::DbmsOutput(false))?;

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
    let plan = invoke(&worker, Task::Explain(format!("SELECT LABEL FROM {name}")))?;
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
    Ok(())
}
