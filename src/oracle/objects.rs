use std::{io::Read, sync::atomic::AtomicBool};

use oracledb::{Connection, ToDbValue};

use super::{Error, Grid, Result, check_cancel, grid::Fetch, qualified_name};

pub const OBJECT_TYPES: &[&str] = &[
    "All",
    "TABLE",
    "VIEW",
    "MATERIALIZED VIEW",
    "SEQUENCE",
    "SYNONYM",
    "PROCEDURE",
    "FUNCTION",
    "PACKAGE",
    "PACKAGE BODY",
    "TYPE",
    "TYPE BODY",
    "TRIGGER",
    "INDEX",
    "CONSTRAINT",
    "CLUSTER",
    "DATABASE LINK",
    "JAVA SOURCE",
    "INVALID",
];

#[derive(Clone, PartialEq, Eq)]
pub struct ObjectRef {
    pub owner: String,
    pub name: String,
    pub kind: String,
    pub status: String,
}

impl ObjectRef {
    pub fn identifier(&self) -> String {
        qualified_name(&self.owner, &self.name)
    }

    pub fn has_rows(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "TABLE" | "VIEW" | "MATERIALIZED VIEW" | "SYNONYM"
        )
    }

    pub fn query(&self) -> String {
        format!("SELECT *\nFROM {};\n", self.identifier())
    }

    pub fn count(&self) -> String {
        format!(
            "SELECT COUNT(*) AS row_count\nFROM {};\n",
            self.identifier()
        )
    }
}

pub struct ObjectDetails {
    pub object: ObjectRef,
    pub sections: Vec<Grid>,
    pub source: String,
}

pub(super) fn list(
    connection: &Connection,
    schema: &str,
    filter: &str,
    kind: &str,
    cancel: &AtomicBool,
) -> Result<Vec<ObjectRef>> {
    let kind_filter = (kind != "All").then_some(kind);
    let pattern = filter.trim();
    let escaped = pattern
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = if pattern.is_empty() {
        "%".into()
    } else {
        format!("%{escaped}%")
    };

    let (query, params): (&str, &[&dyn ToDbValue]) = match kind {
        "DATABASE LINK" => (
            "SELECT owner, db_link, 'DATABASE LINK', 'VALID' FROM all_db_links
             WHERE owner = :1 AND UPPER(db_link) LIKE UPPER(:2) ESCAPE '\\' ORDER BY db_link",
            &[&schema, &pattern],
        ),
        "CONSTRAINT" => (
            "SELECT owner, constraint_name, 'CONSTRAINT', status FROM all_constraints
             WHERE owner = :1 AND UPPER(constraint_name) LIKE UPPER(:2) ESCAPE '\\' ORDER BY constraint_name",
            &[&schema, &pattern],
        ),
        _ => (
            "SELECT owner, object_name, object_type, status FROM all_objects
             WHERE owner = :schema AND UPPER(object_name) LIKE UPPER(:pattern) ESCAPE '\\'
             AND subobject_name IS NULL
             AND (:kind IS NULL OR (:kind = 'INVALID' AND status = 'INVALID') OR object_type = :kind)
             ORDER BY object_type, object_name",
            &[&schema, &pattern, &kind_filter, &kind_filter, &kind_filter],
        ),
    };
    connection
        .query(query, params)?
        .take(10_000)
        .map(|row| {
            check_cancel(cancel)?;
            let row = row?;
            Ok(ObjectRef {
                owner: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                status: row.get(3)?,
            })
        })
        .collect()
}

pub(super) fn schemas(connection: &Connection, cancel: &AtomicBool) -> Result<Vec<String>> {
    connection
        .query("SELECT username FROM all_users ORDER BY username", &[])?
        .take(10_000)
        .map(|row| {
            check_cancel(cancel)?;
            Ok(row?.get(0)?)
        })
        .collect()
}

pub(super) fn describe(
    connection: &Connection,
    object: ObjectRef,
    cancel: &AtomicBool,
) -> Result<ObjectDetails> {
    let owner = &object.owner;
    let name = &object.name;
    let args: &[&dyn ToDbValue] = &[owner, name];
    let mut sections = Vec::new();

    if object.has_rows() && object.kind != "SYNONYM" {
        for (title, query) in [
            ("Columns", "SELECT column_id, column_name, data_type, data_length, data_precision, data_scale, nullable, data_default
                        FROM all_tab_columns WHERE owner = :1 AND table_name = :2 ORDER BY column_id"),
            ("Constraints", "SELECT constraint_name, constraint_type, status, r_owner, r_constraint_name
                            FROM all_constraints WHERE owner = :1 AND table_name = :2 ORDER BY constraint_name"),
            ("Indexes", "SELECT index_name, index_type, uniqueness, status, tablespace_name
                        FROM all_indexes WHERE table_owner = :1 AND table_name = :2 ORDER BY index_name"),
            ("Triggers", "SELECT trigger_name, triggering_event, trigger_type, status
                         FROM all_triggers WHERE table_owner = :1 AND table_name = :2 ORDER BY trigger_name"),
            ("Grants", "SELECT grantee, privilege, grantable, grantor
                       FROM all_tab_privs WHERE table_schema = :1 AND table_name = :2 ORDER BY grantee, privilege"),
        ] {
            sections.push(query_grid(connection, title, query, args, cancel)?);
        }
    }

    if object.kind == "SYNONYM" {
        sections.push(query_grid(
            connection, "Target",
            "SELECT table_owner, table_name, db_link FROM all_synonyms WHERE owner = :1 AND synonym_name = :2",
            args, cancel
        )?);
    }

    for (title, query) in [
        ("Dependencies", "SELECT referenced_owner, referenced_name, referenced_type, dependency_type
                          FROM all_dependencies WHERE owner = :1 AND name = :2 ORDER BY referenced_owner, referenced_name"),
        ("References", "SELECT owner, name, type, dependency_type
                        FROM all_dependencies WHERE referenced_owner = :1 AND referenced_name = :2 ORDER BY owner, name"),
    ] {
        sections.push(query_grid(connection, title, query, args, cancel)?);
    }
    let typed: &[&dyn ToDbValue] = &[owner, name, &object.kind];
    sections.push(query_grid(connection, "Errors",
        "SELECT line, position, attribute, text FROM all_errors WHERE owner = :1 AND name = :2 AND type = :3 ORDER BY sequence",
        typed, cancel)?);
    let mut source = String::new();
    for row in connection.query(
        "SELECT text FROM all_source WHERE owner = :1 AND name = :2 AND type = :3 ORDER BY line", typed
    )?.take(50_000) {
        check_cancel(cancel)?;
        let line: Option<String> = row?.get(0)?;
        if let Some(line) = line {
            if source.len() + line.len() > 4 * 1024 * 1024 {
                source.push_str("\n-- Remaining source omitted.\n");
                break;
            }
            source.push_str(&line);
            if !line.ends_with('\n') {
                source.push('\n');
            }
        }
    }

    Ok(ObjectDetails {
        object,
        sections,
        source,
    })
}

pub(super) fn query_grid(
    connection: &Connection,
    title: &str,
    sql: &str,
    args: &[&dyn ToDbValue],
    cancel: &AtomicBool,
) -> Result<Grid> {
    check_cancel(cancel)?;
    let cursor = connection
        .statement(sql)?
        .fetch_array_size(32)
        .fetch_lobs()
        .build()?
        .query(args)?;
    let mut page = Fetch::new(0, title.into(), cursor).page(1_000, cancel)?;
    if page.more.take().is_some() {
        page.title.push_str(" (first page)");
    }
    Ok(page)
}

pub(super) fn ddl(
    connection: &Connection,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<String> {
    check_cancel(cancel)?;
    let kind = object.kind.replace(' ', "_");
    let query = "SELECT DBMS_METADATA.GET_DDL(:1, :2, :3) FROM dual";
    let mut row = connection
        .statement(query)?
        .fetch_lobs()
        .build()?
        .query_row(&[&kind, &object.name, &object.owner])?;
    let mut ddl = String::new();
    const DDL_LIMIT: usize = 8 * 1024 * 1024;
    row.take::<oracledb::Lob>(0)?
        .take((DDL_LIMIT + 1) as u64)
        .read_to_string(&mut ddl)
        .map_err(oracledb::Error::from)?;
    if ddl.len() > DDL_LIMIT {
        return Err(Error::Input(
            "Object DDL exceeds the 8 MiB worksheet limit.".into(),
        ));
    }
    let ddl = ddl.trim();
    if matches!(
        object.kind.as_str(),
        "PACKAGE"
            | "PACKAGE BODY"
            | "FUNCTION"
            | "PROCEDURE"
            | "TRIGGER"
            | "TYPE BODY"
            | "TYPE"
            | "JAVA SOURCE"
    ) {
        Ok(format!(
            "{ddl}{}\n/\n",
            if ddl.ends_with(';') { "" } else { ";" }
        ))
    } else {
        Ok(format!(
            "{ddl}{}\n",
            if ddl.ends_with(';') { "" } else { ";" }
        ))
    }
}
