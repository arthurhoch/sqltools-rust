use std::{error::Error, time::Duration};

use sqltools_rust::oracle::{
    Bind, BindType, Cell, Credentials, Event, Grid, ObjectDetails, ObjectRef, Profile, SessionInfo,
    Task, Transaction, Worker,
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

fn connected_worker() -> Result<Worker, Box<dyn Error>> {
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
    Ok(worker)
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
            describe(&worker, table.clone())?,
            ddl_tokens(&worker, table)?,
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
#[ignore = "requires the disposable Oracle Free service configured in GitHub Actions"]
fn recycle_bin_sums_partition_segments_once_for_each_table_and_index() -> Result<(), Box<dyn Error>>
{
    let worker = connected_worker()?;
    let suffix = uuid::Uuid::new_v4().simple().to_string()[..12].to_ascii_uppercase();
    let table_name = format!("ST_BIN_{suffix}");
    let index_name = format!("ST_BIN_IDX_{suffix}");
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
            &format!("CREATE INDEX {index_name} ON {table_name}(id) LOCAL;"),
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
                 WHERE segment_name IN ('{table_name}', '{index_name}') GROUP BY segment_name;"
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
    assert_eq!(expected.rows.len(), 2);
    assert!(
        catalog.rows.len() > 2,
        "Fixture failed to recycle partition segments"
    );
    let relevant: Vec<_> = browser
        .rows
        .iter()
        .filter(|row| catalog.rows.iter().any(|entry| entry[0] == row[object]))
        .collect();
    assert_eq!(
        relevant.len(),
        2,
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
