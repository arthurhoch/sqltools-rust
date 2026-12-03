# SQLTools 2.0 compatibility

The reference is SQLTools 2.0 build 41. The comparison uses the resource menus in `SQLTools/SQLTools.rc`, the keymap and settings, the bundled help, and the original editor and worksheet implementations.

| Area | Available | Differences from the original |
| --- | --- | --- |
| Desktop | Classic toolbar artwork, menus, tabs, ruler, resizable tool panes, toolbar visibility, cascade, worksheet tiling, and classic keymap import | Native dialogs and fonts vary by platform. Free movement of child windows, toolbar customization, and remapping the system clipboard keys remain uncovered. |
| Worksheets | Bookmarks, numbered bookmarks, expandable outline with per-worksheet state and cursor tracking, code folding, templates, SQL highlighting, split view, rectangular edits, line wrapping, diff, and SQL and PL/SQL formatting | Both reference profiles match all 41 SELECT statements and all 45 PL/SQL units. Some OpenEditor commands and settings remain uncovered. |
| Files and sessions | File tree, Open Files, recursive search, classic workspace and snapshot read/write, tab and caret restore, file location, encodings and line endings, conflict detection, recovery, and the application launcher | File context menus open installed Tortoise client dialogs on Windows and use command-line clients for read-only inspection across platforms. |
| Oracle | Service name, SID, TNS, SYSDBA/SYSOPER, profile import and updates, native credential storage, reconnect, explicit transactions, read-only mode, DBMS output, calibrated session statistics, and connection abandonment | Authentication and networking depend on the thin driver. A retired session can continue an in-flight call until the driver returns. Legacy encrypted password import remains uncovered. |
| Scripts | Statement, selection, script, from cursor, step, SQL*Plus binds, interactive substitution, and the interactive `CONNECT` prompt | External SQL*Plus execution and complete OCI bind semantics remain uncovered. |
| Objects | Schema filters, dictionary properties, partition and type metadata, package members, quick query and count, DDL, dependencies, recycle bin, and heap-table transformation scripts | Some object-specific administration and schema extraction options remain uncovered. |
| Results | Fetch more, search, stable sorting, rectangular and disjoint cell selection, JSON and other clipboard and file formats, drag-and-drop, pivot, native HTML/XML cell previews, and history | Grid search operates on fetched rows. The cell preview supports a subset of HTML markup. |
| Printing | Native queues, worksheet and grid pagination, selection printing, PDF preview and export, margin settings, and page ranges | Physical printer output, device margins, and classic worksheet print coloring still need verification. |
| Explain Plan | Expandable plan tree, step properties, and Oracle DBMS_XPLAN output | Display and formatting differ for some Oracle versions and plan shapes. |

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
