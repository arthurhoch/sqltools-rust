# SQLTools 2.0 build 41 formatter fixtures

These paired excerpts come from the SQLTools 2.0 build 41 source distribution
by Aleksey Kochetov and contributors. They retain the original SQL and expected
output with LF line endings and no trailing blank lines in the expected output.
They are covered by the repository's GNU General
Public License, version 3. See [LICENSE](../../../LICENSE).

- `exceptions.sql` and `exceptions.good` come from `TestScripts/PLSQL_FORMATTER_TEMPLATE.sql` and its `.good` file, in `INPUT 1`.
- `predicate.sql` and `predicate.good` come from the second employee query in `TestScripts/SQL_FORMATTER_SELECT.sql` and its `.good` file.
- `join.sql` and `join.good` come from the first join example in those SELECT files.
- `update.sql` and `update.good` are the complete `TestScripts/SQL_FORMATTER_UPDATE` pair. The comparison allows trailing line breaks to differ because the formatter preserves the source's end-of-file whitespace.
- `delete.sql` and `delete.good` are the complete `TestScripts/SQL_FORMATTER_DELETE` pair. The trailing comma before the semicolon in one `RETURNING` clause is present in both upstream files.
- `merge.sql` and `merge.good` are the complete `TestScripts/SQL_FORMATTER_MERGE` pair. The test uses the original brick profile with up to ten items per row. The formatter preserves one extra blank line between statements that the original removes.
