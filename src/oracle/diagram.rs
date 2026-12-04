use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use oracledb::Connection;

use super::{Error, Result, Worker, check_cancel, session};

#[derive(Default)]
pub(crate) struct Catalog {
    pub tables: Vec<Table>,
    pub relationships: Vec<Relationship>,
}

pub(crate) struct Table {
    pub name: String,
    pub comment: Option<String>,
    pub columns: Vec<Column>,
}

#[derive(Default)]
pub(crate) struct Column {
    pub name: String,
    pub data_type: String,
    pub comment: Option<String>,
    pub primary: bool,
    pub unique: bool,
    pub foreign: bool,
    pub nullable: bool,
}

impl Column {
    pub fn key_label(&self) -> &'static str {
        match (self.primary, self.unique, self.foreign) {
            (true, _, true) => "PK/FK",
            (true, _, false) => "PK",
            (false, true, true) => "UQ/FK",
            (false, true, false) => "UQ",
            (false, false, true) => "FK",
            _ => "",
        }
    }
}

#[derive(Default)]
pub(crate) struct Relationship {
    pub child: usize,
    pub parent: usize,
    pub name: String,
    pub columns: Vec<(usize, usize)>,
    pub parent_optional: bool,
    pub child_unique: bool,
    pub enabled: bool,
}

impl Relationship {
    pub fn other_table(&self, table: usize) -> usize {
        if self.child == table {
            self.parent
        } else {
            self.child
        }
    }
}

pub(crate) struct CatalogLoad {
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<Catalog>>,
}

impl CatalogLoad {
    pub(crate) fn poll(&self) -> Option<Result<Catalog>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(Error::Driver("The diagram catalog worker stopped.")))
            }
        }
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for CatalogLoad {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Worker {
    pub(crate) fn load_diagram_catalog(
        &self,
        schema: String,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<CatalogLoad> {
        let request = self
            .last_login
            .lock()
            .map_err(|_| Error::Driver("The Oracle login is unavailable."))?
            .clone()
            .ok_or(Error::Offline)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (send, result) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("sqltools-diagram-catalog".into())
            .spawn(move || {
                let catalog = session::open_catalog_connection(request, &worker_cancel)
                    .and_then(|connection| read_catalog(&connection, &schema, &worker_cancel));
                let _ = send.send(catalog);
                wake();
            })
            .map_err(|_| Error::Driver("Could not start the diagram catalog worker."))?;
        Ok(CatalogLoad { cancel, result })
    }
}

fn read_catalog(connection: &Connection, schema: &str, cancel: &AtomicBool) -> Result<Catalog> {
    check_cancel(cancel)?;
    let mut tables = BTreeMap::<String, Table>::new();
    let table_rows = connection.query(
        "SELECT t.table_name, n.comments
         FROM SYS.ALL_TABLES t LEFT JOIN SYS.ALL_TAB_COMMENTS n
           ON n.owner COLLATE BINARY = t.owner AND n.table_name COLLATE BINARY = t.table_name
           AND n.table_type = 'TABLE'
         WHERE t.owner COLLATE BINARY = :1 AND t.dropped = 'NO' AND t.nested = 'NO'",
        &[&schema],
    )?;
    for row in table_rows {
        check_cancel(cancel)?;
        let row = row?;
        let name: String = row.get(0)?;
        tables.insert(
            name.clone(),
            Table {
                name,
                comment: row.get(1)?,
                columns: Vec::new(),
            },
        );
    }

    check_cancel(cancel)?;
    let column_rows = connection.query(
        "SELECT c.table_name, c.column_name, c.data_type, n.comments, c.nullable
         FROM SYS.ALL_TAB_COLUMNS c LEFT JOIN SYS.ALL_COL_COMMENTS n
           ON n.owner COLLATE BINARY = c.owner AND n.table_name COLLATE BINARY = c.table_name
           AND n.column_name COLLATE BINARY = c.column_name
         WHERE c.owner COLLATE BINARY = :1
         ORDER BY c.table_name, c.column_id, c.column_name",
        &[&schema],
    )?;
    for row in column_rows {
        check_cancel(cancel)?;
        let row = row?;
        if let Some(table) = tables.get_mut(row.get::<&str>(0)?) {
            table.columns.push(Column {
                name: row.get(1)?,
                data_type: row.get(2)?,
                comment: row.get(3)?,
                primary: false,
                unique: false,
                foreign: false,
                nullable: row.get::<&str>(4)? == "Y",
            });
        }
    }
    let mut tables: Vec<_> = tables.into_values().collect();
    let relationships = read_relationships(connection, schema, cancel, &mut tables)?;
    Ok(Catalog {
        tables,
        relationships,
    })
}

struct Key {
    table: usize,
    kind: KeyKind,
    columns: Vec<(u16, usize)>,
    enabled: bool,
    complete: bool,
}

enum KeyKind {
    Primary,
    Unique,
    Foreign(Option<String>),
}

fn read_keys(
    connection: &Connection,
    schema: &str,
    cancel: &AtomicBool,
    tables: &mut [Table],
) -> Result<HashMap<String, Key>> {
    // Joining these dictionary views can materialize far more rows than the selected schema contains.
    check_cancel(cancel)?;
    let headers = connection.statement(
        "SELECT table_name, constraint_name, constraint_type, r_owner, r_constraint_name, status
         FROM SYS.ALL_CONSTRAINTS
         WHERE owner COLLATE BINARY = :1 AND constraint_type IN ('P', 'U', 'R')",
    )?.fetch_array_size(1024).build()?.query(&[&schema])?;
    let mut keys = HashMap::new();
    for row in headers {
        check_cancel(cancel)?;
        let row = row?;
        let table: &str = row.get(0)?;
        let Ok(table) = tables.binary_search_by(|item| item.name.as_str().cmp(table)) else {
            continue;
        };
        let kind = match row.get::<&str>(2)? {
            "P" => KeyKind::Primary,
            "U" => KeyKind::Unique,
            "R" if row.get::<Option<&str>>(3)? == Some(schema) => KeyKind::Foreign(row.get(4)?),
            "R" => KeyKind::Foreign(None),
            _ => continue,
        };
        keys.insert(
            row.get(1)?,
            Key {
                table,
                kind,
                columns: Vec::new(),
                enabled: row.get::<&str>(5)? == "ENABLED",
                complete: true,
            },
        );
    }

    check_cancel(cancel)?;
    let columns = connection
        .statement(
            "SELECT constraint_name, column_name, position FROM SYS.ALL_CONS_COLUMNS
         WHERE owner COLLATE BINARY = :1",
        )?
        .fetch_array_size(1024)
        .build()?
        .query(&[&schema])?;
    for row in columns {
        check_cancel(cancel)?;
        let row = row?;
        let Some(key) = keys.get_mut(row.get::<&str>(0)?) else {
            continue;
        };
        let name: &str = row.get(1)?;
        if let Some((index, column)) = tables[key.table]
            .columns
            .iter_mut()
            .enumerate()
            .find(|(_, column)| column.name == name)
        {
            match key.kind {
                KeyKind::Primary => column.primary = true,
                KeyKind::Unique => column.unique = true,
                KeyKind::Foreign(_) => column.foreign = true,
            }
            key.columns.push((row.get(2)?, index));
        } else {
            key.complete = false;
        }
    }
    for key in keys.values_mut() {
        key.columns.sort_unstable();
    }
    Ok(keys)
}

fn read_relationships(
    connection: &Connection,
    schema: &str,
    cancel: &AtomicBool,
    tables: &mut [Table],
) -> Result<Vec<Relationship>> {
    let keys = read_keys(connection, schema, cancel, tables)?;
    let mut enforced_keys = vec![Vec::new(); tables.len()];
    for key in keys.values().filter(|key| {
        key.enabled
            && key.complete
            && !key.columns.is_empty()
            && !matches!(key.kind, KeyKind::Foreign(_))
    }) {
        enforced_keys[key.table].push(&key.columns);
    }
    let mut relationships = Vec::new();
    for (name, key) in &keys {
        check_cancel(cancel)?;
        let KeyKind::Foreign(Some(referenced)) = &key.kind else {
            continue;
        };
        let Some(parent) = keys
            .get(referenced)
            .filter(|parent| parent.complete && !matches!(parent.kind, KeyKind::Foreign(_)))
        else {
            continue;
        };
        if !key.complete
            || key.columns.is_empty()
            || key.columns.len() != parent.columns.len()
            || key
                .columns
                .iter()
                .zip(&parent.columns)
                .any(|(child, parent)| child.0 != parent.0)
        {
            continue;
        }
        let child = key.table;
        let parent_optional = key
            .columns
            .iter()
            .any(|&(_, column)| tables[child].columns[column].nullable);
        let child_unique = enforced_keys[child].iter().any(|unique| {
            unique
                .iter()
                .all(|&(_, key_column)| key.columns.iter().any(|&(_, column)| column == key_column))
        });
        let columns = key
            .columns
            .iter()
            .zip(&parent.columns)
            .map(|(&(_, child), &(_, parent))| (child, parent))
            .collect();
        relationships.push(Relationship {
            child,
            parent: parent.table,
            name: name.clone(),
            columns,
            parent_optional,
            child_unique,
            enabled: key.enabled,
        });
    }
    relationships
        .sort_unstable_by(|a, b| (a.child, a.parent, &a.name).cmp(&(b.child, b.parent, &b.name)));
    Ok(relationships)
}

#[cfg(test)]
mod tests {
    use std::{error::Error as StdError, time::Duration};

    use zeroize::Zeroizing;

    use super::*;
    use crate::oracle::{Credentials, Event, Profile, SessionInfo, Task, Transaction};

    #[test]
    #[ignore = "requires the disposable SQLTOOLS_TEST Oracle account"]
    fn reads_primary_and_foreign_keys_in_a_separate_session()
    -> std::result::Result<(), Box<dyn StdError>> {
        let port = std::env::var("SQLTOOLS_TEST_PORT")?.parse()?;
        let password = Zeroizing::new(std::env::var("SQLTOOLS_TEST_PASSWORD")?);
        let worker = Worker::start(|| {})?;
        invoke(
            &worker,
            Task::Connect {
                credentials: Credentials {
                    profile: Profile {
                        username: std::env::var("SQLTOOLS_TEST_USER")
                            .unwrap_or_else(|_| "SQLTOOLS_TEST".into()),
                        port,
                        ..Profile::default()
                    },
                    password,
                },
                timeout: 15,
                connect_timeout: 15,
                dbms_output: false,
            },
        )?;
        let parent = format!("DiagramParent{}", std::process::id());
        let child = format!("DIAGRAM_CHILD{}", std::process::id());
        let setup = format!(
            "CREATE TABLE \"{parent}\" (id NUMBER PRIMARY KEY, region NUMBER, code NUMBER, UNIQUE (code, region));\n\
             CREATE TABLE {child} (id NUMBER PRIMARY KEY, parent_id NUMBER REFERENCES \"{parent}\" (id), \
                related NUMBER REFERENCES {child} (id), parent_region NUMBER, parent_code NUMBER NOT NULL, \
                preferred NUMBER NOT NULL UNIQUE, UNIQUE (parent_code, parent_region), \
                FOREIGN KEY (preferred) REFERENCES \"{parent}\" (id), \
                FOREIGN KEY (parent_code, parent_region) REFERENCES \"{parent}\" (code, region));\n\
             COMMENT ON TABLE {child} IS 'Diagram fixture';\n\
             COMMENT ON COLUMN {child}.parent_id IS 'Reference to the parent';\n\
             INSERT INTO \"{parent}\" (id) VALUES (1);"
        );
        let check = (|| -> std::result::Result<_, Box<dyn StdError>> {
            let session = invoke(&worker, worksheet(setup))?;
            assert!(session.pending_transaction);
            let (send, done) = mpsc::sync_channel(1);
            let load = worker.load_diagram_catalog(session.schema, move || {
                let _ = send.send(());
            })?;
            done.recv_timeout(Duration::from_secs(45))?;
            let catalog = load.poll().ok_or("Expected diagram catalog")??;
            let child = catalog
                .tables
                .iter()
                .position(|table| table.name == child)
                .ok_or("Expected child table")?;
            let parent = catalog
                .tables
                .iter()
                .position(|table| table.name == parent)
                .ok_or("Expected parent table")?;
            let columns = &catalog.tables[child].columns;
            assert_eq!(
                catalog.tables[child].comment.as_deref(),
                Some("Diagram fixture")
            );
            assert_eq!(
                columns[1].comment.as_deref(),
                Some("Reference to the parent")
            );
            assert_eq!(catalog.tables[parent].comment, None);
            assert_eq!(
                columns
                    .iter()
                    .map(|col| col.name.as_str())
                    .collect::<Vec<_>>(),
                [
                    "ID",
                    "PARENT_ID",
                    "RELATED",
                    "PARENT_REGION",
                    "PARENT_CODE",
                    "PREFERRED"
                ]
            );
            assert!(columns[0].primary && columns[1].foreign && columns[2].foreign);
            let links: Vec<_> = catalog
                .relationships
                .iter()
                .filter(|link| link.child == child && link.parent == parent)
                .collect();
            assert_eq!(links.len(), 3);
            assert!(links.iter().any(|link| link.columns == [(1, 0)]
                && link.parent_optional
                && !link.child_unique));
            assert!(links.iter().any(|link| link.columns == [(5, 0)]
                && !link.parent_optional
                && link.child_unique));
            assert!(links.iter().any(|link| link.columns == [(4, 2), (3, 1)]
                && link.parent_optional
                && link.child_unique));
            assert!(
                links
                    .iter()
                    .all(|link| link.enabled && !link.name.is_empty())
            );
            assert!(catalog.tables[parent].columns[2].unique);
            assert!(
                catalog
                    .relationships
                    .iter()
                    .any(|link| link.child == child && link.parent == child)
            );
            assert!(invoke(&worker, Task::Ping)?.pending_transaction);
            Ok(())
        })();
        let rollback = invoke(&worker, Task::Transaction(Transaction::Rollback));
        let drop_child = invoke(&worker, worksheet(format!("DROP TABLE {child} PURGE;")));
        let drop_parent = invoke(
            &worker,
            worksheet(format!("DROP TABLE \"{parent}\" PURGE;")),
        );
        check?;
        rollback?;
        drop_child?;
        drop_parent?;
        Ok(())
    }

    fn worksheet(source: String) -> Task {
        Task::Run {
            source,
            start_line: 1,
            rows: 10,
            statistics: false,
            halt_on_error: true,
            progressive: false,
        }
    }

    fn invoke(worker: &Worker, task: Task) -> std::result::Result<SessionInfo, Box<dyn StdError>> {
        if !worker.submit(task, 1) {
            return Err("The worksheet worker did not accept the task".into());
        }
        let mut error = None;
        let mut status = None;
        loop {
            match worker.events.recv_timeout(Duration::from_secs(30))?.1 {
                Event::Error { message, .. } => error = Some(message),
                Event::Status(info) => status = Some(info),
                Event::Finished => break,
                _ => {}
            }
        }
        match error {
            Some(message) => Err(message.into()),
            None => status.ok_or_else(|| "Expected worksheet session status".into()),
        }
    }
}
