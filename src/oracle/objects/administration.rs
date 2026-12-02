use std::sync::atomic::AtomicBool;

use oracledb::Connection;

use crate::oracle::{Error, Result, check_cancel, qualified_name, quote_identifier};

use super::{DictionaryAccess, ObjectRef};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ObjectAdministration {
    Compile,
    Enable,
    Disable,
    Drop,
}

impl ObjectAdministration {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compile => "Compile",
            Self::Enable => "Enable",
            Self::Disable => "Disable",
            Self::Drop => "Drop",
        }
    }

    pub fn supports(self, object: &ObjectRef) -> bool {
        match self {
            Self::Compile => compile_kind(&object.kind).is_some(),
            Self::Enable | Self::Disable => {
                matches!(object.kind.as_str(), "CONSTRAINT" | "TRIGGER")
            }
            Self::Drop => matches!(
                object.kind.as_str(),
                "TABLE"
                    | "VIEW"
                    | "MATERIALIZED VIEW"
                    | "SEQUENCE"
                    | "SYNONYM"
                    | "PROCEDURE"
                    | "FUNCTION"
                    | "PACKAGE"
                    | "PACKAGE BODY"
                    | "TYPE"
                    | "TYPE BODY"
                    | "TRIGGER"
                    | "INDEX"
                    | "CLUSTER"
                    | "CONSTRAINT"
                    | "DATABASE LINK"
                    | "JAVA SOURCE"
                    | "JAVA CLASS"
                    | "JAVA RESOURCE"
            ),
        }
    }
}

pub(in crate::oracle) fn script(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    action: ObjectAdministration,
    objects: &[ObjectRef],
    cancel: &AtomicBool,
) -> Result<String> {
    check_cancel(cancel)?;
    if objects.is_empty() || objects.iter().any(|object| !action.supports(object)) {
        return Err(Error::Input(
            "Select objects that support this operation.".into(),
        ));
    }
    let private_link =
        |object: &ObjectRef| object.kind == "DATABASE LINK" && object.owner != "PUBLIC";
    if objects.iter().any(private_link) {
        let user: String = connection
            .query_row(
                "SELECT SYS_CONTEXT('USERENV', 'SESSION_USER') FROM SYS.DUAL",
                &[],
            )?
            .get(0)?;
        if objects
            .iter()
            .any(|object| private_link(object) && object.owner != user)
        {
            return Err(Error::Input(
                "Connect as the owner to drop a private database link.".into(),
            ));
        }
    }
    let mut sql = String::new();
    for object in objects {
        check_cancel(cancel)?;
        let table = (object.kind == "CONSTRAINT")
            .then(|| constraint_table(connection, dictionary, object, cancel))
            .transpose()?;
        sql.push_str(&statement(action, object, table.as_deref())?);
        sql.push_str(";\n");
    }
    Ok(sql)
}

fn compile_kind(kind: &str) -> Option<(&str, &str)> {
    Some(match kind {
        "PACKAGE BODY" => ("PACKAGE", " BODY"),
        "TYPE BODY" => ("TYPE", " BODY"),
        "FUNCTION" | "PROCEDURE" | "PACKAGE" | "TYPE" | "TRIGGER" | "SYNONYM" | "VIEW"
        | "MATERIALIZED VIEW" | "JAVA SOURCE" | "JAVA CLASS" => (kind, ""),
        _ => return None,
    })
}

fn statement(
    action: ObjectAdministration,
    object: &ObjectRef,
    table: Option<&str>,
) -> Result<String> {
    if object.owner.is_empty() || object.name.is_empty() || !action.supports(object) {
        return Err(Error::Input(
            "Select an Oracle object that supports this operation.".into(),
        ));
    }
    let public = object.owner == "PUBLIC";
    let public_synonym = public && object.kind == "SYNONYM";
    let unqualified = || quote_identifier(&object.name);
    let qualified = || object.identifier();
    let sql = match (action, object.kind.as_str()) {
        (ObjectAdministration::Compile, "SYNONYM") if public_synonym => {
            format!("ALTER PUBLIC SYNONYM {} COMPILE", unqualified())
        }
        (ObjectAdministration::Compile, kind) => {
            let (keyword, body) = compile_kind(kind)
                .ok_or_else(|| Error::Input("This object does not support compilation.".into()))?;
            format!("ALTER {keyword} {} COMPILE{body}", qualified())
        }
        (ObjectAdministration::Drop, "DATABASE LINK") => {
            let scope = if public { "PUBLIC " } else { "" };
            format!("DROP {scope}DATABASE LINK {}", unqualified())
        }
        (ObjectAdministration::Drop, "SYNONYM") if public_synonym => {
            format!("DROP PUBLIC SYNONYM {}", unqualified())
        }
        (ObjectAdministration::Drop, "TABLE") => {
            format!("DROP TABLE {} CASCADE CONSTRAINTS", qualified())
        }
        (action, "CONSTRAINT") => {
            let table =
                table.ok_or_else(|| Error::Input("The constraint table is unavailable.".into()))?;
            let table = qualified_name(&object.owner, table);
            let verb = match action {
                ObjectAdministration::Drop => "DROP",
                ObjectAdministration::Enable => "ENABLE",
                ObjectAdministration::Disable => "DISABLE",
                ObjectAdministration::Compile => unreachable!(),
            };
            format!("ALTER TABLE {table} {verb} CONSTRAINT {}", unqualified())
        }
        (ObjectAdministration::Drop, kind) => format!("DROP {kind} {}", qualified()),
        (ObjectAdministration::Enable, _) => format!("ALTER TRIGGER {} ENABLE", qualified()),
        (ObjectAdministration::Disable, _) => format!("ALTER TRIGGER {} DISABLE", qualified()),
    };
    Ok(sql)
}

fn constraint_table(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    object: &ObjectRef,
    cancel: &AtomicBool,
) -> Result<String> {
    dictionary.read(
        "SELECT table_name FROM SYS.DBA_CONSTRAINTS WHERE owner COLLATE BINARY = :1 AND constraint_name COLLATE BINARY = :2",
        "SELECT table_name FROM SYS.ALL_CONSTRAINTS WHERE owner COLLATE BINARY = :1 AND constraint_name COLLATE BINARY = :2",
        |sql| {
            check_cancel(cancel)?;
            let mut rows = connection.query(sql, &[&object.owner, &object.name])?;
            rows.next().transpose()?
                .ok_or_else(|| Error::Input("The constraint table is unavailable.".into()))?
                .get(0).map_err(Into::into)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{ObjectAdministration::*, *};

    #[test]
    fn commands_use_oracle_object_type_routes_and_preserve_case() -> Result<()> {
        let object = |owner: &str, kind: &str, name: &str| ObjectRef {
            owner: owner.into(),
            name: name.into(),
            kind: kind.into(),
            status: String::new(),
        };
        for (action, object, table, expected) in [
            (
                Compile,
                object("Hr", "PACKAGE BODY", "Routine"),
                None,
                "ALTER PACKAGE \"Hr\".\"Routine\" COMPILE BODY",
            ),
            (
                Compile,
                object("Hr", "TYPE BODY", "Routine"),
                None,
                "ALTER TYPE \"Hr\".\"Routine\" COMPILE BODY",
            ),
            (
                Drop,
                object("Hr", "TYPE BODY", "Routine"),
                None,
                "DROP TYPE BODY \"Hr\".\"Routine\"",
            ),
            (
                Compile,
                object("PUBLIC", "SYNONYM", "Shared"),
                None,
                "ALTER PUBLIC SYNONYM \"Shared\" COMPILE",
            ),
            (
                Drop,
                object("PUBLIC", "SYNONYM", "Shared"),
                None,
                "DROP PUBLIC SYNONYM \"Shared\"",
            ),
            (
                Drop,
                object("PUBLIC", "DATABASE LINK", "SHARED.WORLD"),
                None,
                "DROP PUBLIC DATABASE LINK \"SHARED.WORLD\"",
            ),
            (
                Drop,
                object("Hr", "DATABASE LINK", "LOCAL.WORLD"),
                None,
                "DROP DATABASE LINK \"LOCAL.WORLD\"",
            ),
            (
                Drop,
                object("Hr", "TABLE", "Table"),
                None,
                "DROP TABLE \"Hr\".\"Table\" CASCADE CONSTRAINTS",
            ),
            (
                Enable,
                object("Hr", "TRIGGER", "Trigger"),
                None,
                "ALTER TRIGGER \"Hr\".\"Trigger\" ENABLE",
            ),
            (
                Disable,
                object("Hr", "CONSTRAINT", "Check"),
                Some("Table"),
                "ALTER TABLE \"Hr\".\"Table\" DISABLE CONSTRAINT \"Check\"",
            ),
            (
                Drop,
                object("Hr", "CONSTRAINT", "Check"),
                Some("Table"),
                "ALTER TABLE \"Hr\".\"Table\" DROP CONSTRAINT \"Check\"",
            ),
        ] {
            assert_eq!(statement(action, &object, table)?, expected);
        }
        assert!(statement(Enable, &object("Hr", "TABLE", "Demo"), None).is_err());
        assert!(statement(Drop, &object("Hr", "TABLE; EXECUTE", "Demo"), None).is_err());
        Ok(())
    }
}
