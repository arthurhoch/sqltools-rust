# Changelog

## 0.4.11

- Choose **View → Classic Layout (SQLTools 2.0)** to keep files and objects on the left and object details on the right. Expand folders in place or use **Locate Active Worksheet** to find the current file.
- Rotate the result grid without losing your selection. Shift-click headers to select a range, drag near an edge to keep scrolling, or double-click a header divider to fit a column.
- Open the **Value** panel to inspect the active cell. Switch between text and tree views in **Explain Plan**. Use the HTML and CSV buttons to open results in the default viewer.
- Use **Grid Settings** to customize column formats, multiline cells, fonts, colors, export options and history. CSV copies and files preserve literal escape characters when you choose a custom escape.
- **Parse Binds** adds missing bind variables from the current statement while preserving existing types and values. Login commands stay out of worksheet history.
- Large histories now draw only visible entries. Grid previews limit the text processed per cell. Side tabs and the cursor position fit more reliably with Linux fonts.
- Cancelling a pending Oracle login on Windows now interrupts the socket used by the blocked read.

## 0.4.10

- **Save password** is selected by default for new connections and profiles without a saved password. Existing preferences are respected. Turn the default off in **Connect → Settings…**, or clear the checkbox for the current connection.

## 0.4.9

- Export saved connections as JSON and import them alongside classic XML files. Passwords stay in the system credential store. Imports skip identical profiles and keep profiles with conflicting tags under distinct names.
- Open actions from the saved connections list, worksheet editor, and diagram sidebar. The original toolbar icons are easier to see in dark mode.
- Open Object List and the other side panels in separate windows and dock them again. Open Files shows worksheet names and locations. The Connect list shows aliases and supports sorting and filtering by column.
- Right-click side panel tabs and headings to float, dock, auto-hide or hide individual panels and access their commands. Files entries offer open, reveal, copy location and refresh actions.
- Use classic folder and document artwork in the Files panel. Draw the parent-folder arrow, sort indicators, and worksheet maximize icon independently of system fonts.
- Match the build 41 worksheet tab layout and group supported menu commands in the classic order. Show shortcuts from the current keymap and open per-file encoding and line-ending settings from the worksheet tab.
- Keep the chosen columns visible when zooming out of a schema diagram. Double-click a table to enlarge it and show all columns in a compact inspector.
- Reduce idle window redraws on macOS and render the diagram's background grid with a single repeating texture.
- Give Oracle's DDL generation more time for complex objects such as CLOB storage and nested tables. Worksheet statements continue to use the configured call timeout.
- Update the egui family and Parley together, and upgrade `serde_json` to address two RustSec advisories.

## 0.4.8

- **Tools → Settings** has an **idle session check timeout** for the check that precedes SQL on an idle worksheet session. It defaults to 750 ms and accepts 100 ms to 30 s. Raise it on a high-latency network so that a healthy session is not replaced.

## 0.4.7

- Fixed potential bug in bind variable handling where clippy detected suspicious comparison pattern
- Fixed clippy warning for unnested or-patterns in SQL output formatting
- CI pipeline now passes all checks (fmt, clippy, tests, build, actionlint, cargo audit)

## 0.4.6

- Schema Diagram reads Oracle metadata without joining the dictionary views. It uses the owner's views for the connected user's schema and stops as soon as it confirms a schema has no visible tables.
- A progress bar reflects the steps completed while loading the diagram. Cancel interrupts the diagram connection, and Retry starts a fresh load after an error.
- Help → About SQLTools links to the optional Buy Me a Coffee support page.

## 0.4.5

- Includes the updated Schema Diagram navigation, column cards, and foreign-key connectors.
- The connection dialog has readable saved-profile columns, an arrow cursor across selectable rows, and vertically aligned session options.
- Worksheets can restore an unresponsive idle Oracle session before sending the query. Recovery keeps the active autocommit setting and checks the current schema before execution.

## 0.4.4

- Schema Diagram condenses columns as you zoom out and lets you expand individual cards. It uses the app font and higher-contrast table headers.
- Right-click a table to show, hide, or isolate its direct neighbors, switch column modes, or open its comments and foreign keys.
- Foreign-key connectors attach to the corresponding columns and show cardinality. The inspector shows each named constraint and the ordered column mappings for composite keys.
- Read foreign-key metadata without joining the Oracle dictionary views, reducing catalog load time for dense schemas.
- Table outlines stay visible over the last column row. Separate connectors sharing a column keep their cardinality markers attached.
- Saved connections use wider columns and full-row selection with an arrow cursor. Session options line up vertically, and the connection method shows the fields it needs.
- The worksheet checks idle Oracle sessions before sending SQL. If the connection has stopped responding, it can restore the session and send the pending query once. An open transaction still requires explicit handling.

## 0.4.3

- Run Step finds the current and next statements in a single pass through the worksheet.
- Result copying and non-streaming file exports format data in the background. The operation uses the selection and order from the original grid.
- Progressive scalar results adapt the fetch size in both directions. Incremental grid sorting copies the unchanged prefix in bulk.
- Oracle logout and rollback during teardown share a deadline, so a lost reply cannot hold a disconnect indefinitely.

## 0.4.2

- The interface and PDF exporter share the bundled Hack and Ubuntu Light fonts, eliminating duplicate font data on Windows.
- macOS release executables omit local linker symbols.

## 0.4.1

- Added **Tools → Schema Diagram** with table selection, automatic layout, zoom, and Oracle table and column comments. The diagram loads metadata through a separate read-only connection and keeps selections in memory for the life of the window.
- Dense diagrams show the total number of relationships and draw incoming and outgoing links for the focused table. Filter the **Relationships** tab and select an entry to jump to a related table.
- Shut down Oracle sockets that finish connecting after cancellation. The Windows test starts cancellation after the Oracle handshake has begun.

## 0.3.0

- Added per-profile autocommit, off by default. Scripts can switch modes with `SET AUTOCOMMIT ON` and `SET AUTOCOMMIT OFF`. The status bar shows the active mode and flags writes that Oracle did not confirm before a connection loss.
- Added **Copy password** and **Copy SQL*Plus** to the connection dialog. The SQL*Plus command can use the visible password or prompt for it.
- Updating the login or destination of a saved connection now requires a new password or clearing **Save password**.
- Added a separate Oracle connection deadline. Expired logins close their socket, and reconnecting a blocked session uses the latest saved profile.
- Worksheets show the first batch as soon as it arrives, adjust subsequent fetch sizes to the row width, and report both first-batch and page times.
- CSV and JSON file exports stream selected rows and complete LOB values in the background. Cancelling an export preserves the previous file.
- Added work-area focus shortcuts and arrow navigation in Code Outline. Grid search uses the focused result even with a classic keymap.
- **Ctrl+Shift+C** (**Cmd+Shift+C** on macOS) opens **Copy As** from the result grid. Closing the dialog returns focus to the grid.

## 0.2.0

- Added JSON to result copying and export, with optional query, table name, and column names in Copy As.
- Added cursor tracking to the Code Outline, including automatic expansion and scrolling to the current declaration.
- Formatted incomplete PL/SQL selections while preserving unfinished expressions and the text outside the selection.
- Restored the classic connection layout and added profile updates, saved passwords in the system credential store, and explicit password reveal.
- Reconnect authenticates and initializes a candidate session before replacing the current session. An open transaction must be resolved before reconnecting.
- Reduced Oracle first-page fetch trips by batching rows and reusing the final statistics calibration sample.
- Restored Cascade, horizontal and vertical tiling, Open Files, worksheet switching, and workbook tab context menus.
- Added search, stable sorting, and disjoint record selection to query results. Copy and export follow the displayed order. The Cell Viewer previews text-oriented HTML and XML locally.
- Added individual cell selection and a drag preview. Delimited and markup exports retain selected column positions.
- Matched both original PL/SQL reference profiles for declarations, routines, control flow, conditional compilation, and expression wrapping. Added configurable PL/SQL blank lines and preserved unrecognized directive bodies.
- Matched all 41 SELECT statements in both original formatting profiles, including recursive queries, nested CASE aliases, and comment placement.
- Added expandable declarations and selection from the Code Outline. Each worksheet retains its expansion and last complete outline while edits are unfinished.
- Restored the classic editor display chords and kept the format chords available with either classic keymap. Chord continuations are consumed before reaching the worksheet.
- Increased checkbox and field contrast in both themes. Tab stays in the active dialog, and the connection list supports keyboard selection.
- Added matching-token navigation, automatic closing and surrounding, template tooltips, and opening a worksheet path from the cursor.
- Added the Properties panel, package members and overloads, table and index partition metadata, type attributes, and LOB storage details to Object Viewer.
- Added external table metadata and recycle bin space totals by object. Object browsing uses DBA views when available.
- Added native print setup, print preview, PDF export, and printer queue submission for worksheets and query results.
- Added worksheet diff, structural folding, editable file line endings, and numbered bookmarks in classic workspaces.
- Added a worksheet clipboard ring and restored bookmarked-line commands and workspace key chords.
- Added dictionary-based object resolution and column completion, including projected aliases and CTEs.
- Added interactive SQL*Plus connection prompts, configurable calibrated statistics, and the ability to abandon the current Oracle session.

See the [SQLTools 2.0 compatibility report](https://github.com/arthurhoch/sqltools-rust/blob/v0.2.0/docs/compatibility.md) for platform requirements and remaining differences.

## 0.2.0-beta.1

- Added rectangular worksheet selections and editing, a split worksheet view, and the corresponding classic key bindings.
- Added interactive SQL*Plus substitution, the connection variables `_USER` and `_CONNECT_IDENTIFIER`, and an expandable Explain Plan tree. Script scanning now stops at the cursor.
- Restored grid copy and export formats, row and column selections, and drag-and-drop to the worksheet. The grid draws only visible cells.
- Added classic workspace and snapshot writing, workspace locking, and protection against overwriting a file changed on disk.
- Expanded the Outline to show top-level SQL, package and type declarations, and source previews. Navigation goes to the selected statement or declaration.
- Added the classic record format to worksheet clipboard transfers, including text from files that were deleted on disk.
- Fixed copying column headers from empty query results and added nested table storage to Object Viewer.
- Added tag-driven releases with six desktop targets, checksums, and provenance attestations.

This is a compatibility preview. See [remaining differences](https://github.com/arthurhoch/sqltools-rust/blob/v0.2.0-beta.1/docs/compatibility.md).

## 0.1.0

- First native port of the Oracle worksheet, object browser, and result grid from SQLTools 2.0.
- Built for Windows x64, Linux x64, and macOS x64 and ARM64.
