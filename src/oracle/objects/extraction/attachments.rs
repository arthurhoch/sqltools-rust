use std::{fmt::Write, sync::atomic::AtomicBool};

use oracledb::Connection;

use crate::oracle::{Result, check_cancel, quote_identifier};

use super::{DdlOptions, DictionaryAccess, ObjectRef};

pub(in crate::oracle) fn append(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    options: DdlOptions,
    sql: &mut String,
    cancel: &AtomicBool,
) -> Result<()> {
    let table_like = matches!(object.kind.as_str(), "TABLE" | "VIEW" | "MATERIALIZED VIEW");
    if options.comments && table_like {
        append_comments(connection, dictionary, object, sql, cancel)?;
    }
    if options.grants {
        append_object_grants(connection, dictionary, object, sql, cancel)?;
        if table_like {
            append_column_grants(connection, dictionary, object, sql, cancel)?;
        }
    }
    Ok(())
}

fn append_comments(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    sql: &mut String,
    cancel: &AtomicBool,
) -> Result<()> {
    let (label, dba, all) = if object.kind == "MATERIALIZED VIEW" {
        (
            "MATERIALIZED VIEW",
            "SELECT comments FROM SYS.DBA_MVIEW_COMMENTS WHERE owner COLLATE BINARY = :1 AND mview_name COLLATE BINARY = :2 AND comments IS NOT NULL",
            "SELECT comments FROM SYS.ALL_MVIEW_COMMENTS WHERE owner COLLATE BINARY = :1 AND mview_name COLLATE BINARY = :2 AND comments IS NOT NULL",
        )
    } else {
        (
            "TABLE",
            "SELECT comments FROM SYS.DBA_TAB_COMMENTS WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND comments IS NOT NULL",
            "SELECT comments FROM SYS.ALL_TAB_COMMENTS WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND comments IS NOT NULL",
        )
    };
    let target = object.identifier();
    let args = [&object.owner as &dyn oracledb::ToDbValue, &object.name];
    dictionary.read(dba, all, |query| {
        check_cancel(cancel)?;
        for row in connection.query(query, &args)? {
            check_cancel(cancel)?;
            let comment = oracledb::enquote_literal(row?.get::<&str>(0)?);
            let _ = writeln!(sql, "COMMENT ON {label} {target} IS {comment};");
        }
        Ok(())
    })?;
    dictionary.read(
        "SELECT column_name, comments FROM SYS.DBA_COL_COMMENTS WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND comments IS NOT NULL ORDER BY column_name",
        "SELECT column_name, comments FROM SYS.ALL_COL_COMMENTS WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND comments IS NOT NULL ORDER BY column_name",
        |query| {
            check_cancel(cancel)?;
            for row in connection.query(query, &args)? {
                check_cancel(cancel)?;
                let row = row?;
                let column = quote_identifier(row.get(0)?);
                let comment = oracledb::enquote_literal(row.get::<&str>(1)?);
                let _ = writeln!(sql, "COMMENT ON COLUMN {target}.{column} IS {comment};");
            }
            Ok(())
        },
    )
}

fn append_object_grants(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    sql: &mut String,
    cancel: &AtomicBool,
) -> Result<()> {
    let kind = object.kind.as_str();
    if !matches!(
        kind,
        "TABLE"
            | "VIEW"
            | "MATERIALIZED VIEW"
            | "PROCEDURE"
            | "FUNCTION"
            | "PACKAGE"
            | "TYPE"
            | "SEQUENCE"
            | "JAVA SOURCE"
            | "JAVA CLASS"
            | "JAVA RESOURCE"
            | "LIBRARY"
            | "OPERATOR"
            | "INDEXTYPE"
    ) {
        return Ok(());
    }
    let catalog_kind = if kind == "MATERIALIZED VIEW" {
        "TABLE"
    } else {
        kind
    };
    let target = grant_target(object);
    dictionary.read(
        "SELECT DISTINCT grantee, privilege, grantable, hierarchy FROM SYS.DBA_TAB_PRIVS
         WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND type IN (:3, :4)
         ORDER BY grantee, privilege, grantable, hierarchy",
        "SELECT DISTINCT grantee, privilege, grantable, hierarchy FROM SYS.ALL_TAB_PRIVS
         WHERE table_schema COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 AND type IN (:3, :4)
         ORDER BY grantee, privilege, grantable, hierarchy", |query| {
            check_cancel(cancel)?;
            for row in connection.query(query, &[&object.owner, &object.name, &kind, &catalog_kind])? {
                check_cancel(cancel)?;
                let row = row?;
                let grantee = grant_recipient(row.get(0)?);
                let privilege: &str = row.get(1)?;
                let grant = option(row.get(2)?, " WITH GRANT OPTION");
                let hierarchy = option(row.get(3)?, " WITH HIERARCHY OPTION");
                let _ = writeln!(sql, "GRANT {privilege} ON {target} TO {grantee}{hierarchy}{grant};");
            }
            Ok(())
        },
    )
}

fn append_column_grants(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    sql: &mut String,
    cancel: &AtomicBool,
) -> Result<()> {
    let target = object.identifier();
    dictionary.read(
        "SELECT DISTINCT grantee, privilege, column_name, grantable FROM SYS.DBA_COL_PRIVS
         WHERE owner COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 ORDER BY grantee, privilege, column_name, grantable",
        "SELECT DISTINCT grantee, privilege, column_name, grantable FROM SYS.ALL_COL_PRIVS
         WHERE table_schema COLLATE BINARY = :1 AND table_name COLLATE BINARY = :2 ORDER BY grantee, privilege, column_name, grantable", |query| {
            check_cancel(cancel)?;
            for row in connection.query(query, &[&object.owner, &object.name])? {
                check_cancel(cancel)?;
                let row = row?;
                let grantee = grant_recipient(row.get(0)?);
                let privilege: &str = row.get(1)?;
                let column = quote_identifier(row.get(2)?);
                let grant = option(row.get(3)?, " WITH GRANT OPTION");
                let _ = writeln!(sql, "GRANT {privilege} ({column}) ON {target} TO {grantee}{grant};");
            }
            Ok(())
        },
    )
}

fn grant_target(object: &ObjectRef) -> String {
    let name = object.identifier();
    match object.kind.as_str() {
        "JAVA SOURCE" => format!("JAVA SOURCE {name}"),
        "JAVA RESOURCE" => format!("JAVA RESOURCE {name}"),
        _ => name,
    }
}

fn grant_recipient(name: &str) -> String {
    if name == "PUBLIC" {
        name.into()
    } else {
        quote_identifier(name)
    }
}

fn option<'a>(catalog_value: &str, clause: &'a str) -> &'a str {
    if catalog_value == "YES" { clause } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_grants_use_the_separate_oracle_namespace() {
        let source = ObjectRef {
            owner: "Hr".into(),
            name: "Sample".into(),
            kind: "JAVA SOURCE".into(),
            status: String::new(),
        };
        assert_eq!(grant_target(&source), "JAVA SOURCE \"Hr\".\"Sample\"");
        assert_eq!(grant_recipient("PUBLIC"), "PUBLIC");
        assert_eq!(grant_recipient("CaseSensitive"), "\"CaseSensitive\"");
    }
}
