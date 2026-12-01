# SQLTools 2.0 compatibility

The reference is SQLTools 2.0 build 41. The comparison uses the resource menus in `SQLTools/SQLTools.rc`, the keymap and settings, the bundled help, and the original editor and worksheet implementations.

| Area | Available | Differences from the original |
| --- | --- | --- |
| Desktop | Classic toolbar artwork, menus, tabs, ruler, and resizable tool panes | Native file dialogs and system font availability vary by platform. MDI layouts and toolbar and keymap customization are incomplete. |
| Worksheets | Bookmarks, outline, find and replace, templates, SQL highlighting, split view, column selection and edits, DML formatting, encodings | Advanced PL/SQL formatting and some OpenEditor commands and settings remain uncovered. |
| Files and sessions | File tree, recursive search, classic workspace and snapshot read/write, tab and caret restore, conflict detection on save, recovery | Native printing, the launcher, and the TortoiseGit/TortoiseSVN shell menu are incomplete. |
| Oracle | Service name, SID, TNS, SYSDBA/SYSOPER, profile import, commit, rollback, read-only mode, DBMS output, statistics | The thin driver's authentication and network support determine compatibility. Immediate interruption of an in-flight call and legacy encrypted password import remain uncovered. |
| Scripts | Statement, selection, script, from cursor, step, binds, SQL*Plus commands, and interactive substitution | External SQL*Plus execution and some historical commands and variable types remain uncovered. |
| Objects | Schema filters, metadata, quick query and count, DDL, dependencies, recycle bin, and heap-table transformation scripts | Some object-specific administration and schema extraction options remain uncovered. |
| Results | Fetch more, row and column selection, copy and export, drag-and-drop to the worksheet, pivot, cell viewer, and history | Native printing and rendered HTML/XML in the cell viewer remain uncovered. |
| Explain Plan | Expandable plan tree, step properties, and Oracle DBMS_XPLAN output | Display and formatting differ for some Oracle versions and plan shapes. |

The Oracle integration suite uses Oracle Free 23. A successful run covers the cases listed in `tests/oracle_live.rs`. It does not establish compatibility with every historical Oracle release.

Desktop CI builds and tests the x64 and ARM64 targets for Linux, macOS, and Windows. Visual fidelity depends on the desktop environment and fonts. Performance depends on the workload. A general equal-or-faster claim requires a side-by-side run of the original Windows application under the same workload and configuration.

The [script benchmark](../tests/script_performance.rs) reports nine-run medians for a synthetic 20,000-statement worksheet. It exercises parsing and cursor lookup without launching the desktop or contacting Oracle.

```sh
cargo test --release --locked --test script_performance -- --ignored --nocapture
```
