use std::{
    collections::{BTreeSet, VecDeque},
    sync::atomic::AtomicBool,
};

use oracledb::{Connection, ToDbValue};

use crate::oracle::{Cell, Error, Result, check_cancel};

use super::{COLUMNS_SECTION, DictionaryAccess, ObjectDetails, ObjectRef, column_names};

const NAME_CACHE_ENTRIES: usize = 128;
const COLUMN_CACHE_ENTRIES: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub struct Identifier {
    pub text: String,
    pub quoted: bool,
}

impl Identifier {
    fn catalog(text: String) -> Self {
        Self { text, quoted: true }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ObjectName {
    pub owner: Option<Identifier>,
    pub name: Identifier,
}

#[derive(Clone)]
pub struct ObjectResolution {
    pub synonyms: Vec<ObjectRef>,
    pub target: ResolvedTarget,
}

#[derive(Clone)]
pub enum ResolvedTarget {
    Local(ObjectRef),
    Remote {
        owner: Option<String>,
        name: String,
        link: String,
    },
    Missing {
        owner: Option<String>,
        name: String,
    },
    Cycle,
}

#[derive(Default)]
pub(in crate::oracle) struct ObjectCache {
    names: VecDeque<(ObjectName, ObjectResolution)>,
    columns: VecDeque<CachedColumns>,
}

struct CachedColumns {
    owner: String,
    name: String,
    columns: Vec<String>,
}

impl ObjectCache {
    pub(in crate::oracle) fn clear(&mut self) {
        self.names.clear();
        self.columns.clear();
    }

    pub(in crate::oracle) fn resolve(
        &mut self,
        connection: &Connection,
        dictionary: &mut DictionaryAccess,
        name: &ObjectName,
        cancel: &AtomicBool,
    ) -> Result<Option<ObjectResolution>> {
        check_cancel(cancel)?;
        if let Some(position) = self.names.iter().position(|(cached, _)| cached == name)
            && let Some(entry) = self.names.remove(position)
        {
            let result = entry.1.clone();
            self.names.push_back(entry);
            return Ok(Some(result));
        }
        let result = resolve(connection, dictionary, name, cancel)?;
        if let Some(found) = &result
            && matches!(
                found.target,
                ResolvedTarget::Local(_) | ResolvedTarget::Remote { .. }
            )
        {
            if self.names.len() == NAME_CACHE_ENTRIES {
                self.names.pop_front();
            }
            self.names.push_back((name.clone(), found.clone()));
        }
        Ok(result)
    }

    pub(in crate::oracle) fn columns(
        &mut self,
        connection: &Connection,
        dictionary: &mut DictionaryAccess,
        object: &ObjectRef,
        cancel: &AtomicBool,
    ) -> Result<Vec<String>> {
        check_cancel(cancel)?;
        if !object.has_rows() || object.kind == "SYNONYM" {
            return Ok(Vec::new());
        }
        if let Some(position) = self.column_position(object)
            && let Some(entry) = self.columns.remove(position)
        {
            let columns = entry.columns.clone();
            self.columns.push_back(entry);
            return Ok(columns);
        }
        let columns = column_names(connection, dictionary, object, cancel)?;
        self.remember_columns(object, columns.clone());
        Ok(columns)
    }

    pub(in crate::oracle) fn remember_description(&mut self, details: &ObjectDetails) {
        // A truncated description has a page suffix and cannot fill the column cache.
        let Some(grid) = details
            .sections
            .iter()
            .find(|grid| grid.title == COLUMNS_SECTION)
        else {
            return;
        };
        let Some(name_index) = grid
            .columns
            .iter()
            .position(|column| column.name == "COLUMN_NAME")
        else {
            return;
        };
        let names = grid.rows.iter().map(|row| match row.get(name_index)? {
            Cell::Text(name) => Some(name.clone()),
            _ => None,
        });
        if let Some(columns) = names.collect() {
            self.remember_columns(&details.object, columns);
        }
    }

    fn column_position(&self, object: &ObjectRef) -> Option<usize> {
        self.columns
            .iter()
            .position(|entry| entry.owner == object.owner && entry.name == object.name)
    }

    fn remember_columns(&mut self, object: &ObjectRef, columns: Vec<String>) {
        if let Some(position) = self.column_position(object) {
            self.columns.remove(position);
        }
        if columns.is_empty() {
            return;
        }
        if self.columns.len() == COLUMN_CACHE_ENTRIES {
            self.columns.pop_front();
        }
        self.columns.push_back(CachedColumns {
            owner: object.owner.clone(),
            name: object.name.clone(),
            columns,
        });
    }
}

fn resolve(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    input: &ObjectName,
    cancel: &AtomicBool,
) -> Result<Option<ObjectResolution>> {
    if input.name.text.is_empty()
        || input
            .owner
            .as_ref()
            .is_some_and(|owner| owner.text.is_empty())
    {
        return Err(Error::Input("Enter an Oracle object name.".into()));
    }
    let mut owner = input.owner.clone();
    let mut name = input.name.clone();
    let mut allow_public = owner.is_none();
    let mut synonyms = Vec::new();
    let mut visited = BTreeSet::new();
    let target = loop {
        let Some((object, target)) = find_object(
            connection,
            dictionary,
            owner.as_ref(),
            &name,
            allow_public,
            cancel,
        )?
        else {
            if synonyms.is_empty() {
                return Ok(None);
            }
            break ResolvedTarget::Missing {
                owner: owner.map(|owner| owner.text),
                name: name.text,
            };
        };
        let Some((target_owner, target_name, link)) = target else {
            break ResolvedTarget::Local(object);
        };
        if !visited.insert((object.owner.clone(), object.name.clone())) {
            break ResolvedTarget::Cycle;
        }
        synonyms.push(object);
        if let Some(link) = link {
            break ResolvedTarget::Remote {
                owner: target_owner,
                name: target_name,
                link,
            };
        }
        // The catalog can store the synonym's creator as the owner of a public target.
        allow_public = target_owner.as_deref().is_none_or(|owner| {
            synonyms
                .last()
                .is_some_and(|synonym| owner == synonym.owner || synonym.owner == "PUBLIC")
        });
        owner = target_owner.map(Identifier::catalog);
        name = Identifier::catalog(target_name);
    };
    Ok(Some(ObjectResolution { synonyms, target }))
}

macro_rules! object_lookup {
    ($objects:literal, $synonyms:literal) => {
        concat!(
            "WITH requested AS (
                SELECT CASE WHEN :requested_owner IS NULL THEN SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA')
                            WHEN :owner_quoted = 1 THEN :requested_owner ELSE UPPER(:requested_owner) END AS owner_name,
                       CASE WHEN :name_quoted = 1 THEN :requested_name ELSE UPPER(:requested_name) END AS object_name
                FROM SYS.DUAL
             ), candidates AS (
                SELECT o.owner, o.object_name, o.object_type, o.status,
                       CAST(NULL AS VARCHAR2(128)) AS target_owner,
                       CAST(NULL AS VARCHAR2(128)) AS target_name,
                       CAST(NULL AS VARCHAR2(128)) AS db_link,
                       CASE WHEN o.object_type IN ('PACKAGE BODY', 'TYPE BODY', 'INDEX', 'TRIGGER') THEN 2 ELSE 0 END AS priority
                FROM ", $objects, " o CROSS JOIN requested r
                WHERE o.object_name COLLATE BINARY = r.object_name
                  AND o.owner COLLATE BINARY = r.owner_name
                  AND o.subobject_name IS NULL
                  AND o.object_type IN ('TABLE', 'VIEW', 'MATERIALIZED VIEW', 'SEQUENCE',
                       'PROCEDURE', 'FUNCTION', 'PACKAGE', 'PACKAGE BODY', 'TYPE', 'TYPE BODY', 'INDEX', 'TRIGGER')
                UNION ALL
                SELECT s.owner, s.synonym_name, 'SYNONYM', o.status, s.table_owner, s.table_name, s.db_link,
                       CASE WHEN s.owner COLLATE BINARY = 'PUBLIC' THEN 1 ELSE 0 END
                FROM ", $synonyms, " s CROSS JOIN requested r
                LEFT JOIN ", $objects, " o ON o.owner COLLATE BINARY = s.owner
                     AND o.object_name COLLATE BINARY = s.synonym_name
                     AND o.object_type = 'SYNONYM' AND o.subobject_name IS NULL
                WHERE s.synonym_name COLLATE BINARY = r.object_name
                  AND (s.owner COLLATE BINARY = r.owner_name
                       OR :allow_public = 1 AND s.owner COLLATE BINARY = 'PUBLIC')
             )
             SELECT owner, object_name, object_type, status, target_owner, target_name, db_link
             FROM candidates
             ORDER BY priority, CASE WHEN object_type = 'MATERIALIZED VIEW' THEN 0 ELSE 1 END, object_type
             FETCH FIRST 1 ROW ONLY"
        )
    };
}

type SynonymTarget = (Option<String>, String, Option<String>);
type NameCandidate = (ObjectRef, Option<SynonymTarget>);

fn find_object(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    owner: Option<&Identifier>,
    name: &Identifier,
    allow_public: bool,
    cancel: &AtomicBool,
) -> Result<Option<NameCandidate>> {
    let requested_owner = owner.map(|owner| owner.text.as_str());
    let owner_quoted = u32::from(owner.is_some_and(|owner| owner.quoted));
    let name_quoted = u32::from(name.quoted);
    let allow_public = u32::from(allow_public);
    let params: &[(&str, &dyn ToDbValue)] = &[
        ("requested_owner", &requested_owner),
        ("owner_quoted", &owner_quoted),
        ("requested_name", &name.text),
        ("name_quoted", &name_quoted),
        ("allow_public", &allow_public),
    ];
    dictionary.read(
        object_lookup!("SYS.DBA_OBJECTS", "SYS.DBA_SYNONYMS"),
        object_lookup!("SYS.ALL_OBJECTS", "SYS.ALL_SYNONYMS"),
        |sql| {
            check_cancel(cancel)?;
            let mut rows = connection.statement(sql)?.build()?.query_named(params)?;
            rows.next()
                .transpose()?
                .map(|row| {
                    let object = ObjectRef {
                        owner: row.get(0)?,
                        name: row.get(1)?,
                        kind: row.get(2)?,
                        status: row.get::<Option<String>>(3)?.unwrap_or_default(),
                    };
                    let target = if object.kind == "SYNONYM" {
                        Some((row.get(4)?, row.get(5)?, row.get(6)?))
                    } else {
                        None
                    };
                    Ok((object, target))
                })
                .transpose()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::{Column, Grid};

    #[test]
    fn complete_description_warms_column_cache_in_catalog_order() {
        let mut cache = ObjectCache::default();
        let mut description = ObjectDetails {
            object: ObjectRef {
                owner: "TEST".into(),
                name: "COLUMNS_TEST".into(),
                kind: "TABLE".into(),
                status: "VALID".into(),
            },
            properties: Vec::new(),
            package_members: Vec::new(),
            sections: vec![Grid {
                title: COLUMNS_SECTION.into(),
                columns: vec![Column {
                    name: "COLUMN_NAME".into(),
                    data_type: "VARCHAR2".into(),
                }],
                rows: vec![vec![Cell::Text("Z".into())], vec![Cell::Text("a".into())]],
                more: None,
            }],
            source: String::new(),
        };
        cache.remember_description(&description);
        let cached = cache.columns.front().unwrap();
        assert!(cached.columns == ["Z", "a"]);
        cache.clear();
        description.sections[0].title.push_str(" (first page)");
        cache.remember_description(&description);
        assert!(cache.columns.is_empty());
    }
}
