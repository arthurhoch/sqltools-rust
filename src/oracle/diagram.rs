use std::{
    collections::{BTreeMap, BTreeSet},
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

pub(crate) struct Column {
    pub name: String,
    pub data_type: String,
    pub comment: Option<String>,
    pub primary: bool,
    pub foreign: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Relationship {
    pub child: usize,
    pub parent: usize,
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
        "SELECT c.table_name, c.column_name, c.data_type, n.comments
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
                foreign: false,
            });
        }
    }
    let mut tables: Vec<_> = tables.into_values().collect();
    let mut links = BTreeSet::new();
    check_cancel(cancel)?;
    let keys = connection
        .statement(
            "SELECT k.table_name, k.constraint_type, kc.column_name, p.table_name
         FROM SYS.ALL_CONSTRAINTS k JOIN SYS.ALL_CONS_COLUMNS kc
           ON kc.owner COLLATE BINARY = k.owner
           AND kc.constraint_name COLLATE BINARY = k.constraint_name
         LEFT JOIN SYS.ALL_CONSTRAINTS p
           ON p.owner COLLATE BINARY = k.r_owner AND p.owner COLLATE BINARY = k.owner
           AND p.constraint_name COLLATE BINARY = k.r_constraint_name
           AND p.constraint_type IN ('P', 'U')
         WHERE k.owner COLLATE BINARY = :1 AND k.constraint_type IN ('P', 'R')",
        )?
        .fetch_array_size(1024)
        .build()?
        .query(&[&schema])?;
    for row in keys {
        check_cancel(cancel)?;
        let row = row?;
        let (table, kind, column, parent) = (
            row.get::<&str>(0)?,
            row.get::<&str>(1)?,
            row.get::<&str>(2)?,
            row.get::<Option<&str>>(3)?,
        );
        let Ok(child) = tables.binary_search_by(|item| item.name.as_str().cmp(table)) else {
            continue;
        };
        if let Some(column) = tables[child]
            .columns
            .iter_mut()
            .find(|item| item.name == column)
        {
            column.primary |= kind == "P";
            column.foreign |= kind == "R";
        }
        if let Some(parent) = parent
            && let Ok(parent) = tables.binary_search_by(|item| item.name.as_str().cmp(parent))
        {
            links.insert((child, parent));
        }
    }
    let relationships = links
        .into_iter()
        .map(|(child, parent)| Relationship { child, parent })
        .collect();
    Ok(Catalog {
        tables,
        relationships,
    })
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
                        username: "SQLTOOLS_TEST".into(),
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
            "CREATE TABLE \"{parent}\" (id NUMBER PRIMARY KEY);\n\
             CREATE TABLE {child} (id NUMBER PRIMARY KEY, parent_id NUMBER REFERENCES \"{parent}\" (id), \
                related NUMBER REFERENCES {child} (id));\n\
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
                ["ID", "PARENT_ID", "RELATED"]
            );
            assert!(columns[0].primary && columns[1].foreign && columns[2].foreign);
            assert!(
                catalog
                    .relationships
                    .iter()
                    .any(|link| link.child == child && link.parent == parent)
            );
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
