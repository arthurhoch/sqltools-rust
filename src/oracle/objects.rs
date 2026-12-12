pub(super) mod administration;
pub(super) mod extraction;
mod resolve;

use std::{collections::BTreeSet, io::Read, sync::atomic::AtomicBool, time::Duration};

use oracledb::{Connection, Cursor, Row, ToDbValue};

use super::{Cell, Error, Grid, Result, check_cancel, grid::Fetch, qualified_name};

pub use administration::ObjectAdministration;
pub use extraction::DdlOptions;
pub(super) use resolve::ObjectCache;
pub use resolve::{Identifier, ObjectName, ObjectResolution, ResolvedTarget};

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
    pub properties: Vec<(String, Cell)>,
    pub package_members: Vec<PackageMember>,
    pub sections: Vec<Grid>,
    pub source: String,
}

pub struct PackageMember {
    pub name: String,
    pub subprogram_id: u32,
    pub overload: Option<String>,
    pub arguments: Vec<PackageArgument>,
}

pub struct PackageArgument {
    pub name: Option<String>,
    pub position: u32,
    pub data_type: String,
    pub direction: String,
    pub defaulted: bool,
}

#[derive(Default)]
pub(super) struct DictionaryAccess {
    denied: BTreeSet<&'static str>,
}

impl DictionaryAccess {
    fn read<T>(
        &mut self,
        dba: &'static str,
        all: &'static str,
        mut query: impl FnMut(&str) -> Result<T>,
    ) -> Result<T> {
        if !self.denied.contains(dba) {
            match query(dba) {
                Err(Error::Database {
                    code: 942 | 1031, ..
                }) => {
                    self.denied.insert(dba);
                }
                result => return result,
            }
        }
        query(all)
    }
}

pub(super) fn list(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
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

    let (dba, all, params): (&str, &str, &[&dyn ToDbValue]) = match kind {
        "DATABASE LINK" => (
            "SELECT owner, db_link, 'DATABASE LINK', 'VALID' FROM SYS.DBA_DB_LINKS
             WHERE owner = :1 AND UPPER(db_link) LIKE UPPER(:2) ESCAPE '\\' ORDER BY db_link",
            "SELECT owner, db_link, 'DATABASE LINK', 'VALID' FROM SYS.ALL_DB_LINKS
             WHERE owner = :1 AND UPPER(db_link) LIKE UPPER(:2) ESCAPE '\\' ORDER BY db_link",
            &[&schema, &pattern],
        ),
        "CONSTRAINT" => (
            "SELECT owner, constraint_name, 'CONSTRAINT', status FROM SYS.DBA_CONSTRAINTS
             WHERE owner = :1 AND UPPER(constraint_name) LIKE UPPER(:2) ESCAPE '\\' ORDER BY constraint_name",
            "SELECT owner, constraint_name, 'CONSTRAINT', status FROM SYS.ALL_CONSTRAINTS
             WHERE owner = :1 AND UPPER(constraint_name) LIKE UPPER(:2) ESCAPE '\\' ORDER BY constraint_name",
            &[&schema, &pattern],
        ),
        _ => (
            "SELECT owner, object_name, object_type, status FROM SYS.DBA_OBJECTS
             WHERE owner = :schema AND UPPER(object_name) LIKE UPPER(:pattern) ESCAPE '\\'
             AND subobject_name IS NULL
             AND (:kind IS NULL OR (:kind = 'INVALID' AND status = 'INVALID') OR object_type = :kind)
             ORDER BY object_type, object_name",
            "SELECT owner, object_name, object_type, status FROM SYS.ALL_OBJECTS
             WHERE owner = :schema AND UPPER(object_name) LIKE UPPER(:pattern) ESCAPE '\\'
             AND subobject_name IS NULL
             AND (:kind IS NULL OR (:kind = 'INVALID' AND status = 'INVALID') OR object_type = :kind)
             ORDER BY object_type, object_name",
            &[&schema, &pattern, &kind_filter, &kind_filter, &kind_filter],
        ),
    };
    dictionary.read(dba, all, |sql| {
        check_cancel(cancel)?;
        connection
            .query(sql, params)?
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
    })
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

pub(super) fn recycle_bin(connection: &Connection, cancel: &AtomicBool) -> Result<Grid> {
    // Oracle gives each table or index and its partitions the same purge object.
    // A local index shares the table's base object but has its own purge object.
    query_grid(
        connection,
        "Recycle Bin",
        "WITH entries AS (
             SELECT object_name, original_name, type, droptime, can_undrop, can_purge,
                    base_object, purge_object, space,
                    CASE
                        WHEN UPPER(type) LIKE 'TABLE%PARTITION' OR type = 'TABLE' THEN 'TABLE'
                        WHEN UPPER(type) LIKE 'INDEX%PARTITION' OR type = 'INDEX' OR type LIKE '% INDEX' THEN 'INDEX'
                        WHEN UPPER(type) LIKE 'LOB%PARTITION' OR type = 'LOB' THEN 'LOB'
                    END AS object_family,
                    CASE WHEN UPPER(type) LIKE '%PARTITION' THEN 1 ELSE 0 END AS part
             FROM SYS.USER_RECYCLEBIN
         ), totals AS (
             SELECT base_object, purge_object, object_family, SUM(NVL(space, 0)) AS blocks,
                    SUM(CASE WHEN part = 0 THEN 1 ELSE 0 END) AS roots
             FROM entries WHERE object_family IS NOT NULL
             GROUP BY base_object, purge_object, object_family
         )
         SELECT e.object_name, e.original_name, e.type, e.droptime, e.can_undrop, e.can_purge,
                CASE WHEN t.roots = 1 THEN t.blocks ELSE NVL(e.space, 0) END AS space_blocks
         FROM entries e LEFT JOIN totals t ON t.base_object = e.base_object
              AND t.purge_object = e.purge_object AND t.object_family = e.object_family
         WHERE e.part = 0 OR NVL(t.roots, 0) <> 1
         ORDER BY e.droptime DESC, e.object_name",
        &[],
        cancel,
    )
}

const COLUMNS_SECTION: &str = "Columns";

macro_rules! column_query {
    ($view:literal, details) => {
        column_query!(
            $view,
            "column_id, column_name, data_type, data_type_owner, data_length, data_precision, data_scale, nullable, data_default"
        )
    };
    ($view:literal, $columns:literal) => {
        concat!(
            "SELECT ", $columns, " FROM ", $view,
            " WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2
              ORDER BY column_id NULLS LAST, column_name COLLATE BINARY"
        )
    };
}

fn column_names(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<Vec<String>> {
    dictionary.read(
        column_query!("SYS.DBA_TAB_COLUMNS", "column_name"),
        column_query!("SYS.ALL_TAB_COLUMNS", "column_name"),
        |sql| {
            check_cancel(cancel)?;
            let mut names = Vec::new();
            for row in connection.query(sql, &[&object.owner, &object.name])? {
                check_cancel(cancel)?;
                names.push(row?.get(0)?);
            }
            Ok(names)
        },
    )
}

pub(super) fn describe(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: ObjectRef,
    cancel: &AtomicBool,
) -> Result<ObjectDetails> {
    let owner = &object.owner;
    let name = &object.name;
    let args: &[&dyn ToDbValue] = &[owner, name];
    let typed: &[&dyn ToDbValue] = &[owner, name, &object.kind];
    let properties = properties(connection, dictionary, &object, cancel)?;
    let mut sections = Vec::new();

    if object.has_rows() && object.kind != "SYNONYM" {
        sections.push(dictionary.read(
            column_query!("SYS.DBA_TAB_COLUMNS", details),
            column_query!("SYS.ALL_TAB_COLUMNS", details),
            |sql| query_grid(connection, COLUMNS_SECTION, sql, args, cancel),
        )?);
        for (title, query) in [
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

    if object.kind == "TABLE" {
        for (title, query) in [
            (
                "Nested Table Storage",
                "SELECT parent_table_column, table_name, table_type_owner, table_type_name, storage_spec, return_type
                 FROM SYS.ALL_NESTED_TABLES WHERE owner = :1 AND parent_table_name = :2
                 ORDER BY parent_table_column, table_name",
            ),
            (
                "LOB Storage",
                "SELECT * FROM SYS.ALL_LOBS WHERE owner = :1 AND table_name = :2 ORDER BY column_name",
            ),
        ] {
            let grid = query_grid(connection, title, query, args, cancel)?;
            if !grid.rows.is_empty() {
                sections.push(grid);
            }
        }
    }

    if properties
        .iter()
        .any(|(name, value)| name == "EXTERNAL" && value.text() == "YES")
    {
        sections.push(query_grid(
            connection,
            "External Table",
            "SELECT * FROM SYS.ALL_EXTERNAL_TABLES WHERE owner = :1 AND table_name = :2",
            args,
            cancel,
        )?);
        sections.push(query_grid(
            connection,
            "External Locations",
            "SELECT directory_owner, directory_name, location FROM SYS.ALL_EXTERNAL_LOCATIONS
             WHERE owner = :1 AND table_name = :2 ORDER BY directory_name, location",
            args,
            cancel,
        )?);
    }

    if properties
        .iter()
        .any(|(name, value)| name == "PARTITIONED" && value.text() == "YES")
    {
        sections.extend(partition_sections(connection, &object, cancel)?);
    }

    if matches!(object.kind.as_str(), "TYPE" | "TYPE BODY") {
        for (title, query) in [
            (
                "Type Attributes",
                "SELECT * FROM SYS.ALL_TYPE_ATTRS WHERE owner = :1 AND type_name = :2 ORDER BY attr_no",
            ),
            (
                "Collection Element",
                "SELECT * FROM SYS.ALL_COLL_TYPES WHERE owner = :1 AND type_name = :2",
            ),
        ] {
            let grid = query_grid(connection, title, query, args, cancel)?;
            if !grid.rows.is_empty() {
                sections.push(grid);
            }
        }
    }

    let mut dependencies = query_grid(
        connection,
        "Dependencies",
        "SELECT referenced_owner, referenced_name, referenced_type, dependency_type, referenced_link_name
         FROM SYS.ALL_DEPENDENCIES WHERE owner = :1 AND name = :2 AND type = :3
         ORDER BY referenced_owner, referenced_name, referenced_link_name",
        typed,
        cancel,
    )?;
    if object.kind == "SYNONYM" {
        let target = query_grid(
            connection,
            "Target",
            "SELECT table_owner, table_name, db_link FROM SYS.ALL_SYNONYMS WHERE owner = :1 AND synonym_name = :2",
            args,
            cancel,
        )?;
        if let Some([owner, name, link]) = target.rows.first().map(Vec::as_slice)
            && *link != Cell::Null
            && !dependencies
                .rows
                .iter()
                .any(|row| row[0] == *owner && row[1] == *name && row[4] == *link)
        {
            dependencies.rows.push(vec![
                owner.clone(),
                name.clone(),
                Cell::Text("REMOTE".into()),
                Cell::Text("SYNONYM TARGET".into()),
                link.clone(),
            ]);
        }
        sections.push(target);
    }
    sections.push(dependencies);
    sections.push(query_grid(
        connection,
        "References",
        "SELECT owner, name, type, dependency_type FROM SYS.ALL_DEPENDENCIES
         WHERE referenced_owner = :1 AND referenced_name = :2 AND referenced_type = :3
           AND referenced_link_name IS NULL ORDER BY owner, name",
        typed,
        cancel,
    )?);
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

    let package_members = if matches!(object.kind.as_str(), "PACKAGE" | "PACKAGE BODY") {
        package_members(connection, args, cancel)?
    } else {
        Vec::new()
    };
    Ok(ObjectDetails {
        object,
        properties,
        package_members,
        sections,
        source,
    })
}

fn properties(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<Vec<(String, Cell)>> {
    let args: &[&dyn ToDbValue] = &[&object.owner, &object.name];
    let typed: &[&dyn ToDbValue] = &[&object.owner, &object.name, &object.kind];
    let (dba, all, binds) = match object.kind.as_str() {
        "TABLE" => (
            "SELECT * FROM SYS.DBA_TABLES WHERE owner = :1 AND table_name = :2",
            "SELECT * FROM SYS.ALL_TABLES WHERE owner = :1 AND table_name = :2",
            args,
        ),
        "VIEW" => (
            "SELECT * FROM SYS.DBA_VIEWS WHERE owner = :1 AND view_name = :2",
            "SELECT * FROM SYS.ALL_VIEWS WHERE owner = :1 AND view_name = :2",
            args,
        ),
        "MATERIALIZED VIEW" => (
            "SELECT * FROM SYS.DBA_MVIEWS WHERE owner = :1 AND mview_name = :2",
            "SELECT * FROM SYS.ALL_MVIEWS WHERE owner = :1 AND mview_name = :2",
            args,
        ),
        "SEQUENCE" => (
            "SELECT * FROM SYS.DBA_SEQUENCES WHERE sequence_owner = :1 AND sequence_name = :2",
            "SELECT * FROM SYS.ALL_SEQUENCES WHERE sequence_owner = :1 AND sequence_name = :2",
            args,
        ),
        "SYNONYM" => (
            "SELECT * FROM SYS.DBA_SYNONYMS WHERE owner = :1 AND synonym_name = :2",
            "SELECT * FROM SYS.ALL_SYNONYMS WHERE owner = :1 AND synonym_name = :2",
            args,
        ),
        "PACKAGE" | "FUNCTION" | "PROCEDURE" => (
            "SELECT * FROM SYS.DBA_PROCEDURES WHERE owner = :1 AND object_name = :2
             AND object_type = :3 AND procedure_name IS NULL",
            "SELECT * FROM SYS.ALL_PROCEDURES WHERE owner = :1 AND object_name = :2
             AND object_type = :3 AND procedure_name IS NULL",
            typed,
        ),
        "TYPE" => (
            "SELECT * FROM SYS.DBA_TYPES WHERE owner = :1 AND type_name = :2",
            "SELECT * FROM SYS.ALL_TYPES WHERE owner = :1 AND type_name = :2",
            args,
        ),
        "TRIGGER" => (
            "SELECT * FROM SYS.DBA_TRIGGERS WHERE owner = :1 AND trigger_name = :2",
            "SELECT * FROM SYS.ALL_TRIGGERS WHERE owner = :1 AND trigger_name = :2",
            args,
        ),
        "INDEX" => (
            "SELECT * FROM SYS.DBA_INDEXES WHERE owner = :1 AND index_name = :2",
            "SELECT * FROM SYS.ALL_INDEXES WHERE owner = :1 AND index_name = :2",
            args,
        ),
        "CONSTRAINT" => (
            "SELECT * FROM SYS.DBA_CONSTRAINTS WHERE owner = :1 AND constraint_name = :2",
            "SELECT * FROM SYS.ALL_CONSTRAINTS WHERE owner = :1 AND constraint_name = :2",
            args,
        ),
        "CLUSTER" => (
            "SELECT * FROM SYS.DBA_CLUSTERS WHERE owner = :1 AND cluster_name = :2",
            "SELECT * FROM SYS.ALL_CLUSTERS WHERE owner = :1 AND cluster_name = :2",
            args,
        ),
        "DATABASE LINK" => (
            "SELECT * FROM SYS.DBA_DB_LINKS WHERE owner = :1 AND db_link = :2",
            "SELECT * FROM SYS.ALL_DB_LINKS WHERE owner = :1 AND db_link = :2",
            args,
        ),
        _ => (
            "SELECT * FROM SYS.DBA_OBJECTS WHERE owner = :1 AND object_name = :2
             AND object_type = :3 AND subobject_name IS NULL",
            "SELECT * FROM SYS.ALL_OBJECTS WHERE owner = :1 AND object_name = :2
             AND object_type = :3 AND subobject_name IS NULL",
            typed,
        ),
    };
    let grid = dictionary.read(dba, all, |sql| {
        query_grid(connection, "Properties", sql, binds, cancel)
    })?;
    Ok(grid.rows.into_iter().next().map_or_else(Vec::new, |row| {
        grid.columns
            .into_iter()
            .map(|column| column.name)
            .zip(row)
            .collect()
    }))
}

fn partition_sections(
    connection: &Connection,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<Vec<Grid>> {
    let queries = match object.kind.as_str() {
        "TABLE" => [
            "SELECT * FROM SYS.ALL_PART_TABLES WHERE owner = :1 AND table_name = :2",
            "SELECT * FROM SYS.ALL_TAB_PARTITIONS WHERE table_owner = :1 AND table_name = :2 ORDER BY partition_position",
            "SELECT * FROM SYS.ALL_TAB_SUBPARTITIONS WHERE table_owner = :1 AND table_name = :2
             ORDER BY partition_name, subpartition_position",
        ],
        "INDEX" => [
            "SELECT * FROM SYS.ALL_PART_INDEXES WHERE owner = :1 AND index_name = :2",
            "SELECT * FROM SYS.ALL_IND_PARTITIONS WHERE index_owner = :1 AND index_name = :2 ORDER BY partition_position",
            "SELECT * FROM SYS.ALL_IND_SUBPARTITIONS WHERE index_owner = :1 AND index_name = :2
             ORDER BY partition_name, subpartition_position",
        ],
        _ => return Ok(Vec::new()),
    };
    let args: &[&dyn ToDbValue] = &[&object.owner, &object.name];
    let mut sections = Vec::new();
    for (title, sql) in ["Partitioning", "Partitions", "Subpartitions"]
        .into_iter()
        .zip(queries)
    {
        let grid = query_grid(connection, title, sql, args, cancel)?;
        if !grid.rows.is_empty() {
            sections.push(grid);
        }
    }
    let key_args: &[&dyn ToDbValue] = &[&object.owner, &object.name, &object.kind];
    for (title, sql) in [
        (
            "Partition Key",
            "SELECT column_position, column_name FROM SYS.ALL_PART_KEY_COLUMNS
             WHERE owner = :1 AND name = :2 AND object_type = :3 ORDER BY column_position",
        ),
        (
            "Subpartition Key",
            "SELECT column_position, column_name FROM SYS.ALL_SUBPART_KEY_COLUMNS
             WHERE owner = :1 AND name = :2 AND object_type = :3 ORDER BY column_position",
        ),
    ] {
        let grid = query_grid(connection, title, sql, key_args, cancel)?;
        if !grid.rows.is_empty() {
            sections.push(grid);
        }
    }
    Ok(sections)
}

fn package_members(
    connection: &Connection,
    args: &[&dyn ToDbValue],
    cancel: &AtomicBool,
) -> Result<Vec<PackageMember>> {
    check_cancel(cancel)?;
    let rows = connection.query(
        "SELECT p.procedure_name, p.subprogram_id, p.overload, a.argument_name, a.position,
                CASE WHEN a.type_owner IS NOT NULL THEN a.type_owner || '.' END
                    || COALESCE(a.type_name, a.data_type)
                    || CASE WHEN a.type_subname IS NOT NULL THEN '.' || a.type_subname END,
                a.in_out, a.defaulted
         FROM SYS.ALL_PROCEDURES p
         LEFT JOIN SYS.ALL_ARGUMENTS a
           ON a.owner = p.owner AND a.object_id = p.object_id AND a.subprogram_id = p.subprogram_id
         WHERE p.owner = :1 AND p.object_name = :2
           AND p.object_type = 'PACKAGE' AND p.procedure_name IS NOT NULL
         ORDER BY p.subprogram_id, a.sequence",
        args,
    )?;
    let mut members: Vec<PackageMember> = Vec::new();
    for row in rows {
        check_cancel(cancel)?;
        let row = row?;
        let subprogram_id = row.get(1)?;
        if members
            .last()
            .is_none_or(|member| member.subprogram_id != subprogram_id)
        {
            members.push(PackageMember {
                name: row.get(0)?,
                subprogram_id,
                overload: row.get(2)?,
                arguments: Vec::new(),
            });
        }
        if let Some(position) = row.get::<Option<u32>>(4)?
            && let Some(member) = members.last_mut()
        {
            member.arguments.push(PackageArgument {
                name: row.get(3)?,
                position,
                data_type: row.get::<Option<String>>(5)?.unwrap_or_default(),
                direction: row.get(6)?,
                defaulted: row.get::<Option<String>>(7)?.as_deref() == Some("Y"),
            });
        }
    }
    Ok(members)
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
    let mut page = Fetch::new(0, title.into(), cursor, false).page(
        1_000,
        &mut super::grid::LobPreviews::default(),
        cancel,
    )?;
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
    let kind = match object.kind.as_str() {
        "DATABASE LINK" => "DB_LINK".to_owned(),
        "PACKAGE" => "PACKAGE_SPEC".to_owned(),
        "TYPE" => "TYPE_SPEC".to_owned(),
        "CONSTRAINT" => {
            let constraint_type: String = connection
                .query_row(
                    "SELECT constraint_type FROM all_constraints WHERE owner = :1 AND constraint_name = :2",
                    &[&object.owner, &object.name],
                )?
                .get(0)?;
            check_cancel(cancel)?;
            if constraint_type == "R" {
                "REF_CONSTRAINT".into()
            } else {
                "CONSTRAINT".into()
            }
        }
        other => other.replace(' ', "_"),
    };
    let (rows, mut row) = ddl_cursor(connection, &[&kind, &object.name, &object.owner])?;
    check_cancel(cancel)?;
    let mut ddl = String::new();
    const DDL_LIMIT: usize = 8 * 1024 * 1024;
    row.take::<oracledb::Lob>(0)?
        .take((DDL_LIMIT + 1) as u64)
        .read_to_string(&mut ddl)
        .map_err(oracledb::Error::from)?;
    drop(rows);
    if ddl.len() > DDL_LIMIT {
        return Err(Error::Input(
            "Object DDL exceeds the 8 MiB worksheet limit.".into(),
        ));
    }
    Ok(format_ddl(&object.kind, &ddl))
}

fn ddl_cursor(connection: &Connection, args: &[&dyn ToDbValue]) -> Result<(Cursor, Row)> {
    const METADATA_TIMEOUT: Duration = Duration::from_secs(90);
    let original = connection.call_timeout()?;
    let extend = original.is_some_and(|timeout| timeout < METADATA_TIMEOUT);
    if extend {
        // Cold dictionary queries inside DBMS_METADATA can outlast an interactive call.
        connection.set_call_timeout(Some(METADATA_TIMEOUT))?;
    }

    let result = (|| {
        let query = "SELECT SYS.DBMS_METADATA.GET_DDL(:1, :2, :3) FROM SYS.DUAL";
        // Keep the fresh cursor alive while the caller reads the metadata CLOB.
        let mut rows = connection
            .statement(query)?
            .fetch_lobs()
            .exclude_from_cache()
            .build()?
            .query(args)?;
        let row = rows
            .next()
            .ok_or(Error::Driver("Oracle did not return object DDL."))??;
        Ok((rows, row))
    })();
    if extend {
        let restored = connection.set_call_timeout(original);
        let metadata = result?;
        restored?;
        return Ok(metadata);
    }
    result
}

fn format_ddl(kind: &str, ddl: &str) -> String {
    let ddl = ddl.trim();
    if ddl.lines().last().is_some_and(|line| line.trim() == "/") {
        return format!("{ddl}\n");
    }
    if kind == "JAVA SOURCE" {
        return format!("{ddl}\n/\n");
    }
    let terminator = if ddl.ends_with(';') { "" } else { ";" };
    if matches!(
        kind,
        "PACKAGE" | "PACKAGE BODY" | "FUNCTION" | "PROCEDURE" | "TRIGGER" | "TYPE BODY" | "TYPE"
    ) {
        format!("{ddl}{terminator}\n/\n")
    } else {
        format!("{ddl}{terminator}\n")
    }
}

/// Draft a rebuild while leaving every change to the worksheet operator.
pub(super) fn transformation_script(
    connection: &Connection,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<String> {
    use super::quote_identifier;
    use std::fmt::Write;

    if object.kind != "TABLE" {
        return Err(Error::Input(
            "Select a table to generate a transformation script.".into(),
        ));
    }
    let owner = &object.owner;
    let table = &object.name;
    let binds: &[&dyn ToDbValue] = &[owner, table];
    let supported: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM all_tables t
         WHERE t.owner = :1 AND t.table_name = :2
           AND t.iot_type IS NULL AND t.cluster_name IS NULL
           AND t.nested = 'NO' AND t.temporary = 'N'
           AND NOT EXISTS (SELECT 1 FROM all_external_tables e
                          WHERE e.owner = t.owner AND e.table_name = t.table_name)
           AND NOT EXISTS (SELECT 1 FROM all_nested_tables n
                          WHERE n.owner = t.owner AND n.parent_table_name = t.table_name)
           AND NOT EXISTS (SELECT 1 FROM all_tab_identity_cols i
                          WHERE i.owner = t.owner AND i.table_name = t.table_name)",
            binds,
        )?
        .get(0)?;
    if supported != 1 {
        return Err(Error::Input(
            "The helper requires a permanent heap table without identity or nested table columns."
                .into(),
        ));
    }

    let mut columns = Vec::new();
    for row in connection.query(
        "SELECT column_name FROM all_tab_cols WHERE owner = :1 AND table_name = :2
         AND user_generated = 'YES' AND virtual_column = 'NO' ORDER BY internal_column_id",
        binds,
    )? {
        check_cancel(cancel)?;
        columns.push(quote_identifier(&row?.get::<String>(0)?));
    }
    if columns.is_empty() {
        return Err(Error::Input("The table has no copyable columns.".into()));
    }
    let columns = columns.join(", ");

    let original = object.identifier();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let backup = format!("SQLTOOLS_BAK_{}", &suffix[..14]).to_ascii_uppercase();
    let backup_qualified = qualified_name(owner, &backup);
    let mut script = String::new();
    writeln!(script, "-- SQLTools Table Transformation Helper\n-- Review and edit the CREATE TABLE statement before running the steps.\n-- Pause writes to the table during the transformation.\n-- The original data remains in {backup_qualified}.\n")
        .map_err(|_| Error::Driver("Could not assemble the transformation script."))?;
    let mut rename = format!(
        "LOCK TABLE {original} IN EXCLUSIVE MODE NOWAIT;\nALTER TABLE {original} RENAME TO {};\n",
        quote_identifier(&backup)
    );
    let mut dependencies = String::new();

    for row in connection.query(
        "SELECT fk.owner, fk.table_name, fk.constraint_name
         FROM all_constraints fk JOIN all_constraints parent
         ON fk.r_owner = parent.owner AND fk.r_constraint_name = parent.constraint_name
         WHERE parent.owner = :1 AND parent.table_name = :2
         AND fk.constraint_type = 'R'
         AND (fk.owner <> parent.owner OR fk.table_name <> parent.table_name)
         ORDER BY fk.owner, fk.table_name, fk.constraint_name",
        binds,
    )? {
        check_cancel(cancel)?;
        let row = row?;
        let fk = ObjectRef {
            owner: row.get(0)?,
            name: row.get(2)?,
            kind: "REF_CONSTRAINT".into(),
            status: String::new(),
        };
        let child = qualified_name(&fk.owner, &row.get::<String>(1)?);
        rename.push_str(&format!(
            "ALTER TABLE {child} DROP CONSTRAINT {};\n",
            quote_identifier(&fk.name)
        ));
        dependencies.push_str(&ddl(connection, &fk, cancel)?);
    }

    for row in connection.query(
        "SELECT constraint_name FROM all_constraints WHERE owner = :1 AND table_name = :2
         AND constraint_type IN ('C', 'P', 'U', 'R') AND generated = 'USER NAME'
         ORDER BY CASE constraint_type WHEN 'R' THEN 0 ELSE 1 END, constraint_name",
        binds,
    )? {
        check_cancel(cancel)?;
        let constraint = quote_identifier(&row?.get::<String>(0)?);
        rename.push_str(&format!(
            "ALTER TABLE {backup_qualified} DROP CONSTRAINT {constraint};\n"
        ));
    }

    for row in connection.query(
        "SELECT i.owner, i.index_name,
                (SELECT COUNT(*) FROM all_constraints c
                 WHERE c.owner = i.table_owner AND c.table_name = i.table_name
                   AND c.index_owner = i.owner AND c.index_name = i.index_name) AS is_constraint
         FROM all_indexes i WHERE i.table_owner = :1 AND i.table_name = :2
           AND i.index_type <> 'LOB' AND i.generated = 'N'
         ORDER BY i.owner, i.index_name",
        binds,
    )? {
        check_cancel(cancel)?;
        let row = row?;
        let index = ObjectRef {
            owner: row.get(0)?,
            name: row.get(1)?,
            kind: "INDEX".into(),
            status: String::new(),
        };
        if row.get::<i64>(2)? == 0 {
            rename.push_str(&format!("DROP INDEX {};\n", index.identifier()));
            dependencies.push_str(&ddl(connection, &index, cancel)?);
        }
    }

    for row in connection.query(
        "SELECT owner, trigger_name FROM all_triggers WHERE table_owner = :1 AND table_name = :2 ORDER BY owner, trigger_name",
        binds,
    )? {
        check_cancel(cancel)?;
        let row = row?;
        let trigger = ObjectRef { owner: row.get(0)?, name: row.get(1)?, kind: "TRIGGER".into(), status: String::new() };
        rename.push_str(&format!("DROP TRIGGER {};\n", trigger.identifier()));
        dependencies.push_str(&ddl(connection, &trigger, cancel)?);
    }

    let definition = ddl(connection, object, cancel)?;
    script.push_str("PROMPT Rename the original table\n");
    script.push_str(&rename);
    script.push_str("\nPROMPT Create the new table\n");
    script.push_str(&definition);
    script.push_str(&format!("\nPROMPT Copy rows from the original table\nINSERT INTO {original} ({columns})\nSELECT {columns}\nFROM {backup_qualified};\nCOMMIT;\n\nPROMPT Restore dependent objects\n"));
    script.push_str(&dependencies);
    append_comments_and_grants(connection, object, cancel, &mut script)?;
    script.push_str(&format!("\nPROMPT Verify source and destination row counts\nSELECT COUNT(*) AS backup_rows FROM {backup_qualified};\nSELECT COUNT(*) AS copied_rows FROM {original};\n"));
    Ok(script)
}

fn append_comments_and_grants(
    connection: &Connection,
    object: &ObjectRef,
    cancel: &AtomicBool,
    script: &mut String,
) -> Result<()> {
    let binds: &[&dyn ToDbValue] = &[&object.owner, &object.name];
    let name = object.identifier();
    for (label, query) in [
        (
            "TABLE",
            "SELECT NULL, comments FROM all_tab_comments WHERE owner = :1 AND table_name = :2 AND comments IS NOT NULL",
        ),
        (
            "COLUMN",
            "SELECT column_name, comments FROM all_col_comments WHERE owner = :1 AND table_name = :2 AND comments IS NOT NULL",
        ),
    ] {
        for row in connection.query(query, binds)? {
            check_cancel(cancel)?;
            let row = row?;
            let suffix = row
                .get::<Option<String>>(0)?
                .map_or_else(String::new, |column| {
                    format!(".{}", super::quote_identifier(&column))
                });
            let comment = oracledb::enquote_literal(&row.get::<String>(1)?);
            script.push_str(&format!(
                "COMMENT ON {label} {name}{suffix} IS {comment};\n"
            ));
        }
    }
    for row in connection.query(
        "SELECT DISTINCT grantee, privilege, grantable FROM all_tab_privs
         WHERE table_schema = :1 AND table_name = :2 ORDER BY grantee, privilege",
        binds,
    )? {
        check_cancel(cancel)?;
        let row = row?;
        let grantee: String = row.get(0)?;
        let grantee = if grantee == "PUBLIC" {
            grantee
        } else {
            super::quote_identifier(&grantee)
        };
        let privilege: String = row.get(1)?;
        let grantable: String = row.get(2)?;
        let option = if grantable == "YES" {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        script.push_str(&format!(
            "GRANT {privilege} ON {name} TO {grantee}{option};\n"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_source_comments_and_type_authid_survive_worksheet_terminators() {
        let java = "CREATE AND COMPILE JAVA SOURCE NAMED \"Example\" AS\n// source comment\nclass Example { int n = 1; }";
        let worksheet = format_ddl("JAVA SOURCE", java);
        assert_eq!(worksheet, format!("{java}\n/\n"));
        assert_eq!(format_ddl("JAVA SOURCE", &worksheet), worksheet);
        let statements = crate::script::split(&worksheet);
        assert_eq!(statements.len(), 1);
        assert_eq!(statements[0].text(&worksheet), java);

        let spec = "CREATE TYPE t AUTHID CURRENT_USER AS OBJECT (id NUMBER)";
        let worksheet = format_ddl("TYPE", spec);
        assert_eq!(worksheet, format!("{spec};\n/\n"));
        let statements = crate::script::split(&worksheet);
        assert_eq!(statements.len(), 1);
        assert_eq!(statements[0].text(&worksheet), spec);
    }

    #[test]
    fn dictionary_falls_back_only_when_access_is_denied() -> Result<()> {
        let mut catalog = DictionaryAccess::default();
        let mut attempted = Vec::new();
        for _ in 0..2 {
            let value = catalog.read("DBA_OBJECTS", "ALL_OBJECTS", |view| {
                attempted.push(view.to_owned());
                if view == "DBA_OBJECTS" {
                    return Err(Error::Database {
                        code: 942,
                        message: String::new(),
                    });
                }
                Ok(1)
            })?;
            assert_eq!(value, 1);
        }
        assert_eq!(attempted, ["DBA_OBJECTS", "ALL_OBJECTS", "ALL_OBJECTS"]);

        let available = catalog.read("DBA_TABLES", "ALL_TABLES", |view| {
            assert_eq!(view, "DBA_TABLES");
            Ok(2)
        })?;
        assert_eq!(available, 2);

        let failed: Result<()> = catalog.read("DBA_TYPES", "ALL_TYPES", |view| {
            assert_eq!(view, "DBA_TYPES");
            Err(Error::Database {
                code: 1002,
                message: String::new(),
            })
        });
        assert!(matches!(failed, Err(Error::Database { code: 1002, .. })));
        Ok(())
    }
}
