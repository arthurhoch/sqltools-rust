# SQLTools 2.0 TODO review

The reference is `SQLTools/ToDoNotes.txt` from the build 41 source archive. The table records the behavior of the current port and the work needed to close each group of items.

| Area | Current behavior | Remaining work |
| --- | --- | --- |
| Outline | The visible panel caches the active worksheet's outline. It shows top-level SQL and package/type declarations, skips anonymous block internals, and jumps to the selected item. Tooltips show its source, and clearing the text clears the outline. | Retain the last valid outline during incomplete edits, add expandable package trees, and use source ranges for folding. |
| SQL and PL/SQL formatting | The formatter handles common DML and PL/SQL blocks, compound triggers, and complete statements in a selection. It preserves Oracle Q/NQ quotes and can resume after unsupported statements. Shift opens settings for indentation, linked MERGE lists, SELECT layout, and explicit alias casing. | Match the full reference layouts and fragment rules. The request to start PL/SQL comments on new lines differs from the inline comment examples in the original help. |
| Editor | Shift+Tab unindents a regular selection, triple-click selects a line, Ctrl+K starts key chords, and F12 opens Object Viewer. | Add rectangular unindent, automatic bracket and quote closing and surrounding, Alt+Click Describe, Ctrl+K then Ctrl+F, template previews, SQL and text command help, and diff. |
| Files and clipboard | Workspaces, snapshots, and clipboard transfers use the classic records. Open Files keeps worksheets and unsaved changes available after external deletion. | Add settings menus on panel backgrounds, a clipboard ring, and a drag payload preview. The Windows clipboard needs the original registered format for direct interop. |
| Grid and cell viewer | Search and sorting operate on fetched rows. Selection includes rectangles and disjoint records. Copy and export follow the visual order. Cell Viewer previews text-oriented HTML and XML locally and preserves raw copy. | Support disjoint selections of individual cells and native printing. |
| Object List and Viewer | Properties shows the first applicable dictionary record. The Viewer includes partition keys and subpartitions, package overloads and arguments, type attributes, nested table storage, CLOB options, and remote synonym targets. | Use `DBA_*` views when accessible, extend metadata for external tables, and add Object List help. |
| DDL and object actions | Single-object DDL uses Oracle's `DBMS_METADATA`; object selection clears on refresh. | Check type declarations with `AUTHID CURRENT_USER`, Java comments and grants, database link DDL, CLOB `CACHE` and external table clauses, and local indexes without redundant partition lists. Export dependencies in creation order. Name commands for selected objects and refresh selection after successful drops. |
| Session and recycle bin | One worker owns the Oracle session. Session statistics have a toggle, and cancellation stops at driver boundaries. | Share descriptor resolution across the viewer and completion within that session, add configurable statistics, and aggregate recycle bin partition space in blocks. Immediate abandonment of an active Oracle call requires cancellation support in the driver. |

## Original test material

- `SQLTools/TestScripts` contains SQL and expected `.good` output for SELECT, INSERT, UPDATE, DELETE, MERGE, and PL/SQL. The PL/SQL formatter help describes selecting a fragment, including when to preserve the original indentation and text.
- `SQLTools/TestScripts/NAMED_TYPES_TEST.sql` contains the `ADDRESS_TYPE`, `ADDRESS_TABLE`, and `COMPANIES` example for nested tables. The original TODO references a `NESTED_TABLE_TEST` workspace.
- The archive lacks the referenced `outlining.sql` and the numbered resynchronization specification for §15. The original syntax and formatter source and the bundled help provide other test material.
