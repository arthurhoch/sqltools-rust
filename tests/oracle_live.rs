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
    let operation = sql.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    invoke(
        worker,
        Task::Run {
            source: sql.into(),
            start_line: 1,
            rows,
            statistics: false,
            halt_on_error: true,
        },
    )
    .map_err(|error| format!("{operation}: {error}").into())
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
    invoke(&worker, Task::Transaction(Transaction::Rollback))?;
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
    let plan = invoke(&worker, Task::Explain(format!("SELECT ID FROM {name}")))?;
    assert!(
        plan.iter()
            .any(|event| matches!(event, Event::Plan(plan) if !plan.rows.is_empty()))
    );
    let transformation = invoke(&worker, Task::TransformTable(object))?;
    assert!(
        transformation
            .iter()
            .any(|event| matches!(event, Event::Ddl { text, .. }
        if text.contains("RENAME TO \"SQLTOOLS_BAK_") && text.contains("INSERT INTO")
        && text.contains(&name)))
    );

    run(&worker, &format!("DROP TABLE {name} PURGE;"), 5)?;
    Ok(())
}
