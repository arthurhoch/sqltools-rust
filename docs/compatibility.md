# SQLTools 2.0 compatibility

The reference is SQLTools 2.0 build 41. The comparison uses the resource menus in `SQLTools/SQLTools.rc`, the keymap and settings, the bundled help, and the original editor and worksheet implementations.

| Area | Available | Differences from the original |
| --- | --- | --- |
| Desktop | Classic toolbar artwork, menus, tabs, ruler, resizable tool panes, toolbar visibility, cascade, worksheet tiling, classic keymap import, and floating, docking, auto-hide and hiding for the six side panels | The default shared dock stays on the left. Classic Layout groups Object Viewer and Properties on the right when the available width reaches 900 logical points. Drag-to-dock, free placement of worksheet windows, toolbar customization, and system clipboard shortcut remapping remain uncovered. |
| Worksheets | Bookmarks, numbered bookmarks, expandable outline with per-worksheet state and cursor tracking, code folding, templates, SQL highlighting, split view, rectangular edits, line wrapping, diff, and SQL and PL/SQL formatting | Both reference profiles match all 41 SELECT statements and all 45 PL/SQL units. Some OpenEditor commands and settings remain uncovered. |
| Files and sessions | File tree, Open Files with names and locations, recursive search, classic workspace and snapshot read/write, tab and caret restore, file location, encodings and line endings, conflict detection, recovery, and the application launcher | File context menus open installed Tortoise client dialogs on Windows and use command-line clients for read-only inspection across platforms. |
| Oracle | Service name, SID, TNS, SYSDBA/SYSOPER, sortable and filterable saved connections, profile import and updates, native credential storage, reconnect, explicit transactions, read-only mode, DBMS output, calibrated session statistics, and connection abandonment | Authentication and networking depend on the thin driver. A retired session can continue an in-flight call until the driver returns. Legacy encrypted password import remains uncovered. |
| Scripts | Statement, selection, script, from cursor, step, SQL*Plus binds, interactive substitution, and the interactive `CONNECT` prompt | External SQL*Plus execution and complete OCI bind semantics remain uncovered. |
| Objects | Schema filters, dictionary properties, partition and type metadata, package members, quick query and count, DDL, dependencies, recycle bin, and heap-table transformation scripts | Some object-specific administration and schema extraction options remain uncovered. |
| Results | Pane pinning, plan view selection, record navigation, column fitting, rotation, fetch more, search, stable sorting, rectangular and disjoint cell selection, file and clipboard formats, drag-and-drop, native HTML/XML cell previews, HTML and CSV default viewers, and history | Navigation and search operate on fetched records. Grid Settings covers fetch and LOB options, column masks, export, CSV and XML, history, and fonts and colors for the five classic panels. Masks support common numeric and date tokens. The font list is limited. The cell preview supports a subset of HTML markup. |
| Printing | Native queues, worksheet and grid pagination, selection printing, PDF preview and export, margin settings, and page ranges | Physical printer output, device margins, and classic worksheet print coloring still need verification. |
| Explain Plan | Expandable plan tree, optional step details with Properties and Predicates tabs, and Oracle DBMS_XPLAN output | Display and formatting differ for some Oracle versions and plan shapes. |

## Later versions and forum requests

The [lookup reports](https://sqltools.net/smf20/index.php?topic=1296.0) and [schema example](https://sqltools.net/smf20/index.php?topic=1295.0) are covered by offline resolution tests. The worksheet recognises a qualified alias and its declaration, including quoted identifiers. Bare column names and schema names in comma-separated FROM lists keep their own meaning.

The [Active Files list](https://sqltools.net/smf20/index.php?topic=1223.0) shares name, location and modified markers with Open Files. [Column insertion and bind discovery](https://sqltools.net/smf20/index.php?topic=1290.15) are explicit actions. The insertion rules follow single-line editing in the 2.5 Object Viewer. A selected range is replaced exactly.

The [3.0 Value panel](https://sqltools.net/smf20/index.php?topic=1305.0) is optional per worksheet. It follows the active cell through sorting and pivoting. Inline text stops at a UTF-8 boundary within 8 KiB. Open uses the existing viewer, and Copy value copies complete loaded text. Deferred LOBs still require a user action. A cached partial preview is labelled and does not offer Copy value. The [64K regression](https://sqltools.net/smf20/index.php?topic=1311.0) is tested with in-memory Unicode strings. Live LOB retrieval still needs Oracle verification.

## Menus and worksheet tabs

**View → Classic Layout (SQLTools 2.0)** follows the right-side grouping in build 41's `MainFrm.cpp` and adds the end marker from `OpenEditor/OEView_2.cpp`. Both layouts keep the original Rust result buttons with full labels, including Query Result, Explain Plan and Find in Files. The buttons wrap onto another row when space is limited. The File Panel loads up to 2,000 entries per directory in the background and supports explicitly saved favorite folders. Auto-hidden tabs stay on the left.

The workbook follows the original top-tab defaults in `MainFrm.cpp` and `OpenEditor/OESettings.cpp`, including an integrated close button on the active tab, filename tooltips, and automatic scrolling to the selected worksheet. `Common/WorkbookMDIFrame.cpp` and `OpenEditor/OpenEditorInc.rc` define the right-click file commands and the Ctrl+right-click document list. Optional tab placement, tab colors, drag reordering and the document-menu button from the Windows control remain separate compatibility items.

| Menus reviewed against the build 41 resources | Remaining differences |
| --- | --- |
| File, Edit, Text, Text/Format and worksheet context menus | The Rust file settings cover save encoding and line endings. The original's per-file editor category, indentation modes, encoding reinterpretation, legacy code-page list, template creation, append-to-clipboard commands, and Send Mail are unavailable. The original splits comment and uncomment into two commands. |
| View, Search, Window and Help | Search uses a combined Find and Replace dialog. The original has splitter movement commands, a separate SQL Short Reference, and additional options for its Windows docking controls. |
| Session, Script and Tools | Session test and reconnect remain distinct commands. The original's alternative execute command, external SQL*Plus, and alternate DBMS_METADATA commands remain separate compatibility gaps. |
| Grid, results, plan and connection context menus | Export and Shell Open saves a named file and requests its default application. The toolbar opens temporary HTML and CSV files. Rust retains its format picker, result search and export formats. Filename templates accept the classic script, counter and date fields. The dedicated plan row menu, connection cleanup and bulk copying of connection strings remain differences. |
| Object List, Object Viewer, Outline and File Panel context menus | Rust exposes its existing query, DDL, filter, selection and file commands. Object-specific list layouts, some object commands and native Windows shell extensions remain platform and feature differences. |

The Oracle integration suite uses Oracle Free 23. A successful run covers the cases listed in `tests/oracle_live.rs`. It does not establish compatibility with every historical Oracle release.

Desktop CI builds and tests the x64 and ARM64 targets for Linux, macOS, and Windows. Visual fidelity depends on the desktop environment and fonts. Performance depends on the workload. A general equal-or-faster claim requires a side-by-side run of the original Windows application under the same workload and configuration.

Shortcut tests exercise the application with both Ctrl modifier encodings used by the desktop backends. They cover both bundled classic keymaps, menu accelerators, and text consumption after a chord. Native interactive checks are still needed for shortcuts intercepted by each operating system or desktop environment.

The [script benchmark](../tests/script_performance.rs) reports nine-run medians for a synthetic 20,000-statement worksheet. It exercises parsing and cursor lookup without launching the desktop or contacting Oracle.

```sh
cargo test --release --locked --test script_performance -- --ignored --nocapture
```

A separate comparison fetched the first 1,000 rows from the same disposable Oracle Free 23 ARM64 instance. Three alternating samples per build gave a median of 30 ms before the fetch change and 22 ms after it. Oracle counted 17 and 4 SQL*Net round trips, respectively. With a local relay injecting 20 ms per block in each direction, the medians were 1,910 ms and 894 ms. The workload measures first-page delivery on that fixture.

The VPN recovery test forwards connections to the disposable Oracle service through a loopback relay with 60 ms of delay in each direction. In each of five cycles a second session observes a committed write while the relay withholds its reply. The relay then drops the old connection. The test reconnects, verifies the write occurred once, and fetches a page from a six-column table. It reports login and first successful read from route restoration, followed by first-batch and 1,000-row timings from query submission. Run it with the same fixture credentials as the integration suite.

```sh
cargo test --release --locked --test oracle_live vpn_recovery -- --ignored --nocapture
```
