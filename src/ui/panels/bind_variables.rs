use std::{borrow::Cow, collections::BTreeSet};

use super::{App, Bind};
use crate::script::{self, Command, TokenKind};

pub(super) fn editable_name(name: &str) -> Cow<'_, str> {
    if name
        .bytes()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, b'_' | b'#' | b'$'))
    {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(crate::oracle::quote_identifier(name))
    }
}

impl App {
    pub(super) fn parse_binds(&mut self) {
        let doc = self.document();
        let text = &doc.sheet.text;
        let caret = script::char_to_byte(text, doc.editor.caret);
        let Some(statement) = script::at_cursor(text, caret)
            .filter(|s| matches!(s.command, Command::Sql | Command::Execute))
        else {
            self.notice("Place the cursor in a SQL statement or PL/SQL block.");
            return;
        };
        let sql = statement.text(text);
        let mut names = BTreeSet::new();
        for token in script::tokens(sql).filter(|t| t.kind == TokenKind::Bind) {
            let raw = &sql[token.bytes.clone()];
            if raw.starts_with(":\"") && (raw.len() < 4 || !raw.ends_with('"')) {
                continue;
            }
            let name = script::bind_name(raw);
            if name.is_empty()
                || (matches!(name.as_str(), "OLD" | "NEW")
                    && sql[token.bytes.end..].trim_start().starts_with('.'))
            {
                continue;
            }
            names.insert(name);
        }
        for (existing, _) in &self.binds {
            names.remove(existing);
        }
        if names.is_empty() {
            self.notice("No missing bind variables in the current statement.");
            return;
        }
        let count = names.len();
        let additions: Vec<_> = names
            .into_iter()
            .map(|name| (name, Bind::default()))
            .collect();
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.set_binds(additions.clone()))
        {
            self.binds.extend(additions);
            self.binds.sort_by(|left, right| left.0.cmp(&right.0));
            self.notice(format!("Added {count} missing binds as NULL text."));
        } else {
            self.notice("The Oracle worker could not add the bind variables.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle::BindType;
    use eframe::egui::Context;

    #[test]
    fn parsing_binds_uses_the_current_statement_and_preserves_existing_values() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.binds.push((
            "ID".into(),
            Bind {
                kind: BindType::Number,
                text: Some("3".into()),
                length: Some(8),
            },
        ));
        let text = r#"select 'á', :other from t;
select :id, :n, :N, :1, :"Mixed Case", q'[ :not_a_bind ]', ':ignored'
from t /* :comment */ where x = :n; -- :line
select :last from dual;"#;
        let caret = text.find(":id").unwrap();
        let doc = app.document_mut();
        doc.sheet.text = text.into();
        doc.editor.select_bytes(text, caret..caret);
        app.parse_binds();
        app.parse_binds();
        let names: Vec<_> = app.binds.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["1", "ID", "Mixed Case", "N"]);
        for (name, bind) in &app.binds {
            assert_eq!(script::bind_name(&editable_name(name)), *name);
            if name == "ID" {
                assert_eq!(bind.kind, BindType::Number);
                assert_eq!(bind.text.as_deref(), Some("3"));
                assert_eq!(bind.length, Some(8));
            } else {
                assert_eq!(bind.kind, BindType::Text);
                assert!(bind.text.is_none());
            }
        }
        assert!(app.job.is_none());
    }

    #[test]
    fn parsing_plsql_ignores_trigger_records_and_never_partially_applies_a_batch() {
        let context = Context::default();
        let mut app = App::initialize(&context, None, Vec::new());
        app.document_mut().sheet.text =
            "begin :new.x := :old.x + :a + :b + :c + :d + :e + :f + :g + :h + :i; end;\n/".into();
        let worker = app.worker.take();
        app.parse_binds();
        assert!(app.binds.is_empty());
        app.worker = worker;
        app.parse_binds();
        assert_eq!(app.binds.len(), 9);
    }
}
