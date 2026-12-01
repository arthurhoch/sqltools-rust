use std::{error::Error, time::Duration};

use sqltools_rust::oracle::{
    Bind, BindType, Cell, Credentials, Event, Grid, ObjectRef, Profile, SessionInfo, Task,
    Transaction, Worker,
};
use sqltools_rust::script::{TokenKind, tokens};
use zeroize::Zeroizing;

fn invoke(worker: &Worker, task: Task) -> Result<Vec<Event>, Box<dyn Error>> {
    assert!(worker.submit(task, 1));
    let mut events = Vec::new();
    let mut error = None;
    loop {
        let (id, event) = worker.events.recv_timeout(Duration::from_secs(60))?;
        assert_eq!(id, 1);
        match event {
            Event::Finished => return error.map_or(Ok(events), Err),
            Event::Error { line, message } => {
                error.get_or_insert_with(|| format!("Worksheet line {line:?}: {message}").into());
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

fn ddl_tokens(worker: &Worker, object: ObjectRef) -> Result<Vec<String>, Box<dyn Error>> {
    let events = invoke(worker, Task::Ddl(vec![object]))?;
    let ddl = events
        .iter()
        .find_map(|event| match event {
            Event::Ddl { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .ok_or("Object DDL was absent")?;
    Ok(tokens(ddl)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|token| ddl[token.bytes].trim_matches('"').to_ascii_uppercase())
        .collect())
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
    let object = |name: &str, kind: &str| ObjectRef {
        owner: "SQLTOOLS_TEST".into(),
        name: name.into(),
        kind: kind.into(),
        status: "VALID".into(),
    };
    let mut cleanup = Vec::new();
    let result = (|| -> Result<_, Box<dyn Error>> {
        for (create, drop) in &fixtures {
            run(worker, create, 5)
                .map_err(|error| format!("Create nested table fixture: {error}"))?;
            cleanup.push(drop);
        }
        let table = object(&companies, "TABLE");
        let details = invoke(worker, Task::Describe(table.clone()))
            .map_err(|error| format!("Describe nested table fixture: {error}"))?;
        let address_ddl = ddl_tokens(worker, object(&address, "TYPE"))
            .map_err(|error| format!("Extract address type specification: {error}"))?;
        let table_ddl = ddl_tokens(worker, table.clone())
            .map_err(|error| format!("Extract nested table DDL: {error}"))?;
        let refused = invoke(worker, Task::TransformTable(table))
            .is_err_and(|error| error.to_string().contains("nested table columns"));
        Ok((details, address_ddl, table_ddl, refused))
    })();
    let mut cleanup_result = Ok(());
    for drop in cleanup.into_iter().rev() {
        let result = run(worker, drop, 5)
            .map(|_| ())
            .map_err(|error| format!("Remove nested table fixture: {error}"));
        cleanup_result = cleanup_result.and(result);
    }
    let (details, address_ddl, table_ddl, refused) = result?;
    cleanup_result?;
    assert!(details.iter().any(|event| matches!(
        event,
        Event::Object(details) if details.sections.iter().any(|section| {
            section.title == "Nested Table Storage" && section.rows.first().is_some_and(|row| {
                row[0].text() == "OFFICES" && row[1].text() == storage && row[3].text() == collection
            })
        })
    )));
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
