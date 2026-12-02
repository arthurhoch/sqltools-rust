# SQLTools 2.0 TODO review

The reference is `SQLTools/ToDoNotes.txt` from the build 41 source archive. The table records the behavior of the current port and the work needed to close each group of items.

| Area | Current behavior | Remaining work |
| --- | --- | --- |
| Outline | The panel shows top-level SQL and expandable declarations with source tooltips, navigation, and selection. Each worksheet keeps its expansion and the last complete outline during unfinished edits. Clearing a worksheet clears its outline. | Add the original SELECT clause detail options and caret tracking. |
| SQL and PL/SQL formatting | Both reference profiles match all 41 SELECT statements and 45 PL/SQL units. The formatter handles compound triggers and complete statements in a selection, preserves Oracle Q/NQ quotes, and resumes after unsupported statements. Shift opens format settings. | Extend fragment formatting to incomplete selections and port the remaining legacy format settings. |
| Editor | Shift+Tab unindents regular and rectangular selections, triple-click selects a line, and Ctrl+K starts key chords. Token matching, auto-pairing, Alt+Click Describe, file opening at the cursor, template previews, diff, and code folding are available. | Expand structural navigation for less common PL/SQL constructs and support rectangular selections in the Split Lines dialog. |
| Files and clipboard | Workspaces, snapshots, and clipboard transfers use the classic records. A worksheet clipboard ring cycles copied text. Open Files retains unsaved changes after external deletion. Dragging grid content shows an excerpt. | Add settings menus on panel backgrounds and the original registered Windows clipboard format. |
| Grid and cell viewer | Search and sorting operate on fetched rows. Selection includes rectangles, disjoint records, and disjoint cells. Copy, print, and export follow the visual order. Cell Viewer previews text-oriented HTML and XML locally and preserves raw copy. | Expand HTML coverage and test physical printers. SQL export requires a rectangular selection. |
| Object List and Viewer | Properties shows the applicable dictionary record. Object Viewer includes partition metadata, package overloads, type attributes, nested storage, LOB options, external tables, and remote synonym targets. Describe and autocomplete share database name resolution and column metadata across the session. | Expand alias-projection completion to multiple catalog wildcards and lateral sources. |
| DDL and object actions | Single-object DDL uses Oracle's `DBMS_METADATA`; object selection clears on refresh. | Check type declarations with `AUTHID CURRENT_USER`, Java comments and grants, database link DDL, CLOB `CACHE` and external table clauses, and local indexes without redundant partition lists. Export dependencies in creation order. Name commands for selected objects and refresh selection after successful drops. |
| Session and recycle bin | The worker owns the Oracle session. Statistics display calibrated changes and totals for a configurable set of counters. Abandon Connection retires the session in the background. Recycle bin totals group partitions with their tables and indexes. | Interrupt a call already in flight when the Oracle driver provides a break operation. |

## Original test material

- `SQLTools/TestScripts` contains SQL and expected `.good` output for SELECT, INSERT, UPDATE, DELETE, MERGE, and PL/SQL. The PL/SQL formatter help describes selecting a fragment, including when to preserve the original indentation and text.
- `SQLTools/TestScripts/NAMED_TYPES_TEST.sql` contains the `ADDRESS_TYPE`, `ADDRESS_TABLE`, and `COMPANIES` example for nested tables. The original TODO references a `NESTED_TABLE_TEST` workspace.
- The archive lacks the referenced `outlining.sql` and the numbered resynchronization specification for §15. The original syntax and formatter source and the bundled help provide other test material.
