mod attachments;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

use oracledb::Connection;
use serde::{Deserialize, Serialize};

use crate::{
    oracle::{Result, check_cancel},
    script::{TokenKind, tokens},
};

use super::{DictionaryAccess, ObjectRef};

pub(in crate::oracle) use attachments::append;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct DdlOptions {
    pub comments: bool,
    pub grants: bool,
    pub order_dependencies: bool,
    pub omit_local_index_partitions: bool,
}

impl Default for DdlOptions {
    fn default() -> Self {
        Self {
            comments: true,
            grants: true,
            order_dependencies: true,
            omit_local_index_partitions: false,
        }
    }
}

type ObjectKey<'a> = (&'a str, &'a str, &'a str);

pub(in crate::oracle) fn order(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    objects: &[ObjectRef],
    cancel: &AtomicBool,
) -> Result<(Vec<usize>, bool)> {
    let mut selected = BTreeMap::new();
    let mut owners = BTreeSet::new();
    let mut index_owners = BTreeSet::new();
    let mut tables = 0;
    for (index, object) in objects.iter().enumerate() {
        selected.insert(
            (
                object.owner.as_str(),
                object.name.as_str(),
                object.kind.as_str(),
            ),
            index,
        );
        owners.insert(object.owner.as_str());
        match object.kind.as_str() {
            "TABLE" => tables += 1,
            "INDEX" => {
                index_owners.insert(object.owner.as_str());
            }
            _ => {}
        }
    }
    let mut edges = BTreeSet::new();
    for owner in owners {
        catalog_dependencies(connection, dictionary, owner, &selected, &mut edges, cancel)?;
        if tables > 1 {
            table_dependencies(connection, dictionary, owner, &selected, &mut edges, cancel)?;
        }
        if index_owners.contains(owner) {
            index_dependencies(connection, dictionary, owner, &selected, &mut edges, cancel)?;
        }
    }
    for object in objects {
        if let Some(spec) = object.kind.strip_suffix(" BODY") {
            add_edge(
                &selected,
                &mut edges,
                (&object.owner, &object.name, &object.kind),
                (&object.owner, &object.name, spec),
            );
        }
    }
    Ok(dependency_order(objects.len(), edges))
}

type Selection<'a> = BTreeMap<ObjectKey<'a>, usize>;
type Edges = BTreeSet<(usize, usize)>;

fn add_edge(
    selected: &Selection<'_>,
    edges: &mut Edges,
    object: ObjectKey<'_>,
    prerequisite: ObjectKey<'_>,
) {
    if let (Some(&object), Some(&prerequisite)) =
        (selected.get(&object), selected.get(&prerequisite))
        && object != prerequisite
    {
        edges.insert((prerequisite, object));
    }
}

fn catalog_dependencies(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    owner: &str,
    selected: &Selection<'_>,
    edges: &mut Edges,
    cancel: &AtomicBool,
) -> Result<()> {
    dictionary.read(
        "SELECT name, type, referenced_owner, referenced_name, referenced_type FROM SYS.DBA_DEPENDENCIES
         WHERE owner COLLATE BINARY = :1 AND referenced_link_name IS NULL",
        "SELECT name, type, referenced_owner, referenced_name, referenced_type FROM SYS.ALL_DEPENDENCIES
         WHERE owner COLLATE BINARY = :1 AND referenced_link_name IS NULL", |sql| {
            check_cancel(cancel)?;
            for row in connection.query(sql, &[&owner])? {
                check_cancel(cancel)?;
                let row = row?;
                let (Some(target_owner), Some(target_name), Some(target_kind)) =
                    (row.get::<Option<&str>>(2)?, row.get::<Option<&str>>(3)?, row.get::<Option<&str>>(4)?) else { continue; };
                add_edge(selected, edges, (owner, row.get(0)?, row.get(1)?), (target_owner, target_name, target_kind));
            }
            Ok(())
        },
    )
}

fn table_dependencies(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    owner: &str,
    selected: &Selection<'_>,
    edges: &mut Edges,
    cancel: &AtomicBool,
) -> Result<()> {
    dictionary.read(
        "SELECT c.table_name, p.owner, p.table_name FROM SYS.DBA_CONSTRAINTS c JOIN SYS.DBA_CONSTRAINTS p
         ON p.owner COLLATE BINARY = c.r_owner AND p.constraint_name COLLATE BINARY = c.r_constraint_name
         WHERE c.owner COLLATE BINARY = :1 AND c.constraint_type = 'R'",
        "SELECT c.table_name, p.owner, p.table_name FROM SYS.ALL_CONSTRAINTS c JOIN SYS.ALL_CONSTRAINTS p
         ON p.owner COLLATE BINARY = c.r_owner AND p.constraint_name COLLATE BINARY = c.r_constraint_name
         WHERE c.owner COLLATE BINARY = :1 AND c.constraint_type = 'R'", |sql| {
            check_cancel(cancel)?;
            for row in connection.query(sql, &[&owner])? {
                check_cancel(cancel)?;
                let row = row?;
                add_edge(selected, edges, (owner, row.get(0)?, "TABLE"), (row.get(1)?, row.get(2)?, "TABLE"));
            }
            Ok(())
        },
    )
}

fn index_dependencies(
    connection: &Connection,
    dictionary: &mut DictionaryAccess,
    owner: &str,
    selected: &Selection<'_>,
    edges: &mut Edges,
    cancel: &AtomicBool,
) -> Result<()> {
    dictionary.read(
        "SELECT index_name, table_owner, table_name FROM SYS.DBA_INDEXES WHERE owner COLLATE BINARY = :1 AND table_type = 'TABLE'",
        "SELECT index_name, table_owner, table_name FROM SYS.ALL_INDEXES WHERE owner COLLATE BINARY = :1 AND table_type = 'TABLE'", |sql| {
            check_cancel(cancel)?;
            for row in connection.query(sql, &[&owner])? {
                check_cancel(cancel)?;
                let row = row?;
                add_edge(selected, edges, (owner, row.get(0)?, "INDEX"), (row.get(1)?, row.get(2)?, "TABLE"));
            }
            Ok(())
        },
    )
}

fn dependency_order(count: usize, edges: Edges) -> (Vec<usize>, bool) {
    let mut remaining = vec![0; count];
    let mut dependents = vec![Vec::new(); count];
    for (prerequisite, object) in edges {
        remaining[object] += 1;
        dependents[prerequisite].push(object);
    }
    let mut ready: BTreeSet<_> = (0..count).filter(|&index| remaining[index] == 0).collect();
    let mut result = Vec::with_capacity(count);
    while let Some(index) = ready.pop_first() {
        result.push(index);
        for &dependent in &dependents[index] {
            remaining[dependent] -= 1;
            if remaining[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    let has_cycle = result.len() != count;
    result.extend((0..count).filter(|&index| remaining[index] != 0));
    (result, has_cycle)
}

pub(in crate::oracle) fn omit_local_partitions(ddl: &str) -> Cow<'_, str> {
    let mut significant = tokens(ddl)
        .filter(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment));
    let mut depth = 0usize;
    while let Some(token) = significant.next() {
        let word = &ddl[token.bytes];
        match word {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            _ if depth == 0
                && token.kind == TokenKind::Word
                && word.eq_ignore_ascii_case("LOCAL") =>
            {
                let Some(open) = significant
                    .next()
                    .filter(|token| &ddl[token.bytes.clone()] == "(")
                else {
                    break;
                };
                if !significant
                    .next()
                    .is_some_and(|token| ddl[token.bytes].eq_ignore_ascii_case("PARTITION"))
                {
                    break;
                }
                depth = 1;
                for token in significant {
                    match &ddl[token.bytes.clone()] {
                        "(" => depth += 1,
                        ")" => {
                            depth -= 1;
                            if depth == 0 {
                                let before = &ddl[..open.bytes.start];
                                let after = &ddl[token.bytes.end..];
                                let separator = if before.ends_with(char::is_whitespace)
                                    || after.starts_with(char::is_whitespace)
                                    || after.starts_with(';')
                                    || after.is_empty()
                                {
                                    ""
                                } else {
                                    " "
                                };
                                return Cow::Owned(format!("{before}{separator}{after}"));
                            }
                        }
                        _ => {}
                    }
                }
                break;
            }
            _ => {}
        }
    }
    Cow::Borrowed(ddl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependencies_order_selected_objects_and_keep_cycles_visible() {
        assert_eq!(
            dependency_order(5, Edges::from([(3, 0), (4, 1), (0, 1)])),
            (vec![2, 3, 0, 4, 1], false)
        );
        assert_eq!(
            dependency_order(5, Edges::from([(0, 1), (1, 0), (2, 4)])),
            (vec![2, 3, 4, 0, 1], true)
        );
    }

    #[test]
    fn local_index_omission_keeps_local_and_preserves_global_partitioning() {
        let local = "CREATE INDEX \"LOCAL\" ON t(col) LOCAL (PARTITION p STORAGE (INITIAL 128), PARTITION q) NOPARALLEL;";
        assert_eq!(
            omit_local_partitions(local),
            "CREATE INDEX \"LOCAL\" ON t(col) LOCAL  NOPARALLEL;"
        );
        let global = "CREATE INDEX idx ON t(col) GLOBAL PARTITION BY RANGE(col) (PARTITION p VALUES LESS THAN (20));";
        assert_eq!(omit_local_partitions(global), global);
        let custom = "CREATE INDEX idx ON t(col) LOCAL STORE IN (ts1, ts2);";
        assert_eq!(omit_local_partitions(custom), custom);
        assert_eq!(
            omit_local_partitions("CREATE INDEX ix ON t(c) LOCAL(PARTITION p)NOPARALLEL;"),
            "CREATE INDEX ix ON t(c) LOCAL NOPARALLEL;"
        );
    }
}
