# SQLTools Rust

SQLTools is a native Oracle worksheet and object browser for Windows, macOS, and Linux. This port keeps the SQLTools 2.0 toolbar icons, worksheet shortcuts, editor ruler, and result panes. It uses Courier New for worksheets and Verdana for grids when those fonts are installed. Set `SQLTOOLS_FONTS_DIR` to use fonts from an additional directory.

## Install

Download and extract the archive for your operating system and processor from the [latest release](https://github.com/arthurhoch/sqltools-rust/releases/latest). Use the ARM64 build for Apple Silicon Macs and the x64 build for Intel Macs.

| Platform | Open after extracting |
| --- | --- |
| Windows | `sqltools-rust.exe` |
| macOS | `SQLTools.app` |
| Linux | `sqltools-rust` |

Each release includes `SHA256SUMS` for the six archives. The macOS app is ad hoc signed. Linux needs an X11 or Wayland session with OpenGL and an XDG desktop portal for file dialogs.

The Oracle connection uses the [same thin driver as DB MCP](https://github.com/arthurhoch/db-mcp), without Oracle Instant Client. SQLTools includes a [local driver change](vendor/oracledb/SQLTOOLS.md) to interrupt login sockets when a connection expires or is cancelled. The desktop code is Rust. The driver links AWS-LC for TLS.

## Use the worksheet

**Autocommit** is off by default. In **Session → Connect**, select it and use **Save** or **Update** to remember it for that profile. **Connect** applies the choice to the new session. The status bar shows **Autocommit ON** while it is active. Each successful DML statement or PL/SQL call commits immediately, including within scripts. A later error or rollback cannot undo an earlier automatic commit. A plain query does not commit, and `SELECT FOR UPDATE` keeps its locks until the transaction ends. Use `SET AUTOCOMMIT OFF` or `SET AUTOCOMMIT ON` on its own line to switch modes within a script. Changing the mode leaves any pending transaction open. A new connection starts with the profile setting.

Select **Session → Connect** for service name, SID, or TNS connections. Use **Save** to create a profile, **Update** to edit the selected profile, or **Import** to load a classic connection XML file. **Save password** is selected by default. Clear it for the current connection or turn off **Save passwords by default** in **Connect → Settings…**. With the option selected, saving a profile or successfully connecting stores the password you entered in the system credential store. The preferences file holds a credential reference. If you change the destination, wallet, or login identity, enter the password for the new connection or clear **Save password** before updating. Renaming the profile keeps its saved password.

Choose **Show** to reveal the entered or saved password, then **Copy password** to copy it. **Copy SQL*Plus** copies a `CONNECT` command to paste at the `SQL>` prompt after starting `sqlplus /nolog`. The command includes the visible password for the matching login when SQL*Plus can quote it safely. Otherwise SQL*Plus prompts for the password. If the username or address contains `&`, the copied text first sets `DEFINE OFF` to preserve that character. For a TNS alias or client wallet, configure the same Oracle Net settings in your SQL*Plus environment.

Use **Session → Reconnect** or **Ctrl+D**, then **E**, to open a fresh session with the last successful login. If you updated the connected profile, Reconnect uses its current settings and prompts for a password when necessary. When the existing session is idle, a failed login leaves it available. If a call is running or the session has an open transaction, **Open New Session** requires confirmation. The previous worker then retires in the background. If the network drops during a write, the status bar marks the previous write as unconfirmed. Reconnect opens a new session. Verify the outcome in Oracle before issuing the statement again.

The **Oracle connection deadline** in **Tools → Settings** covers DNS, login, and session initialization. It defaults to eight seconds and is separate from the timeout for Oracle calls. Changes take effect at the next login. Use **Refresh** in Object List when you need the catalog after reconnecting.

Before the first statement of a run, the worksheet checks a session that has been idle for five seconds without an open transaction or an unconfirmed write. If the connection no longer answers, it opens a new session with the last login, confirms the current schema, and runs the pending statements once. The **idle session check timeout** in **Tools → Settings** bounds that check. It defaults to 750 ms and applies to the next run. Raise it on a high-latency network so that a healthy session is not replaced.

In **Connect**, use **Export…** to save your connection profiles as JSON. Use **Import…** to read that file or a classic SQLTools connections XML file. An identical connection is skipped. If the tag matches a connection with different settings, SQLTools adds a numbered suffix to the imported tag. Passwords stay in the system credential store. Any TNS or wallet paths must exist on the destination computer.

| Shortcut | Action |
| --- | --- |
| **F10** or **Ctrl+Enter** | Execute the statement at the cursor |
| **F5** | Execute the worksheet |
| **Ctrl+F5** | Execute from the cursor |
| **Ctrl+K**, then **E** | Format the worksheet or selection |
| **Ctrl+Shift+K**, then **E** | Open formatting settings |
| **F9** | Explain the current statement |
| **F11** | Query the selected object |
| **F12** | Open the Object Viewer |
| **F7** / **Shift+F7** | Next / previous results tab |
| **Ctrl+F6** / **Ctrl+Shift+F6** | Move focus between the worksheet, sidebar, and results |
| **Esc** | Request cancellation |

A text or column selection limits what is executed. Put a slash on its own line after a PL/SQL block. Commit and rollback apply to the open Oracle session. Oracle's implicit DDL commit rules still apply. Cancellation stops the script at the next driver boundary and can close an interactive prompt immediately. **Session → Abandon Connection** disconnects the worksheet immediately and retires the previous session in the background. Check the database for the outcome of a call that had already been sent.

Use **File → Workspace** to open or save classic `.oe-workspace` files. **Snapshot → Quick Save** writes a dated `.oe-snapshot` with the current tabs and edits. Use the **Grid** menu to copy or export query data. The object browser shows metadata, dependencies, source, and compiler errors, and can open Oracle-generated DDL in a new worksheet.

While Oracle generates object DDL, SQLTools gives the metadata request at least 90 seconds. It restores the connection's configured call timeout before reading the returned CLOB.

Enable **View → Classic Layout (SQLTools 2.0)** to keep the File Panel on the left and Object Viewer and Properties on the right. Narrow windows combine the panels automatically. Use **Ctrl+F6** and **Ctrl+Shift+F6** to move between work areas. Turn off Classic Layout to keep all docked tabs on the left.

Open **File Panel** with **Alt+0**. Use **+** to expand a folder in place, double-click a folder to browse it, or use **Folders** to jump to the active worksheet's folder and manage favorites. The filter below the tree keeps folders visible while showing only scripts or workspaces and snapshots. **View → Locate Active Worksheet** reveals the saved file in the tree, clearing the filter if needed.

**View → Open Files** (**Alt+9**) shows worksheet names, modification marks, and their locations. Its context menu can save or close worksheets, show a file in the system file manager, or copy its location. The **Active Files** arrow at the right end of the tab bar lists all worksheets, including those scrolled out of view.

Double-click a side panel's heading or choose **Floating** to open it in a separate window. Use **Dock** to bring it back. A floating panel's View command or shortcut shows or hides its window. Use **Window** to cascade or tile worksheets and **Ctrl+Tab** to return to the previous worksheet.

In **View → Bind Variables**, **Parse Binds** adds missing variables from the statement at the caret as NULL text values. It preserves declared types and values. Select a variable to edit it with **Set Bind**.

Use **A–Z** in the Object Viewer to switch between alphabetical and dictionary order. Double-click a column in the tree or **Ctrl+double-click** a field heading in the grid to insert its name in the worksheet. **Insert at Cursor** in the context menu does the same thing. When the caret is next to a comma, insertion follows the existing separator.

**F6** switches between the worksheet and a visible query grid. When the worksheet is split, it switches between editor panes. In a focused query result, **Ctrl+F** (**Cmd+F** on macOS) searches loaded rows, and **F3** and **Shift+F3** move between matches. Open a column heading's menu to sort the result. Enable **Value** to inspect the active cell alongside the grid. **Open** shows the available text in a separate window. **Load preview** explicitly requests a deferred LOB.

The pin beside **Query Result** keeps the current pane selected when results arrive. The grid tools move below the tabs in narrow windows. **Rotate grid** keeps the current field and record selected. **The Home**, **Page Up**, **Previous**, **Next**, **Page Down**, and **The End** follow records horizontally after rotation. Page commands first move to the edge of the visible records. A **+** after the count means more rows can be fetched.

The arrow beside **Explain Plan** switches between **Plain Text** and **Tree**. The gear opens **Grid Settings**. Use the HTML or CSV button to open a temporary file in the system's default viewer. A single cell sends the full loaded result. A larger selection sends the selected area in its displayed order and orientation. Save a copy in the viewer if you need it after closing SQLTools.

**Grid → Export and Shell Open** asks for a format and a destination, then opens the completed file. **Export** saves without opening it. CSV files sent to a viewer include a UTF-8 byte order mark and prefix formula-like text with an apostrophe. Ordinary CSV exports preserve the original text unless you configure a text prefix.

Click a row number or a column heading, then Shift+click another to select a range. Ctrl+click adds or removes individual records. To extend a selection by dragging, start on a cell or a row number and hold near the edge. Moving farther past the edge speeds up scrolling. In a rotated grid, drag across the record numbers. Releasing the mouse stops scrolling and brings the last selected record into view. Selection stays within the fetched rows.

Drag a row number sideways to send a row to the worksheet, or hold Alt when dragging a selected value.

**Grid → Format Options → Grid Settings** opens six pages. Choose **Data Grid** for fetch size, lazy LOB loading, hex display, multiline rows, column sizing and cursor wrapping. **Column Formats** previews display masks such as `DD/MM/YYYY`, `HH24:MI:SS.FF3` and `FM999G990D00`. Unsupported masks leave values unchanged. Copy and export use the underlying values. **Data Grid Export** accepts filename templates like `&script_&yyyy-&mm-&dd_&n`. **CSV / XML** controls delimiters, quoting and element names. The quick CSV viewer keeps standard CSV. **History** sets the double-click action, statement limits and scope. **Font and Color** applies settings separately to each results panel. Choose **OK** to save, **Cancel** to discard edits or **Reset page** to restore the current page.

Use **Size Columns to Data** to fit the fetched values or **Size Columns to Headers** to fit the headings. Double-click a header divider to resize one column. The initial width uses a bounded sample. Query timings are in seconds. When a page arrives in stages, the grid shows the elapsed times for both the first batch and the complete page.

Use the close button on the active worksheet tab or middle-click any worksheet tab. Right-click a tab for file commands and **File Settings**, including the encoding and line endings used when saving. **Ctrl** and right-click a tab to list the open worksheets.

Right-click a side panel's tab or heading for **Floating**, **Docking**, **Auto Hide**, **Hide**, and commands specific to that panel. An auto-hidden panel opens from its tab on the left edge and collapses when you click elsewhere. Reopen a hidden panel from **View** or the **Panels** submenu.

Use **Copy As…** in the Query pane (**Ctrl+Shift+C**, or **Cmd+Shift+C** on macOS) to copy selected cells or all fetched rows when there is no selection. Choose JSON, CSV, tab-delimited text, HTML, XML, or SQL and select which metadata to include. SQLTools suggests the table name for a query against a single named source. The table name is editable. JSON includes metadata and rows in separate fields. CSV and tab-delimited output put optional table and query information in leading records.

Query results show a first batch while the rest of the current page loads. The Query pane reports the elapsed time to the first batch and to the full page from the Run command. Open a cell with **Enter** or a double-click to read its preview. The cell viewer and printout use a bounded preview for large LOBs. Copy and export read complete CLOB, NCLOB, and BLOB values from the original session. JSON and CSV represent binary values as Base64. CSV and JSON file exports ask for the destination first and stream the selected rows in the background. The status bar shows row progress. Press **Esc** to cancel. The destination is replaced only after the complete export succeeds. If a locator has expired, run the query again before exporting.

Double-click an object in Object List to open its dictionary properties, or use **Alt+2**. Object Viewer includes package members and their overloads, partition keys, partitions and subpartitions, type attributes, and LOB storage when applicable.

Press **F12** with a selected Object List row in focus to inspect that object. In the editor, **F12** uses the name under the cursor. In an execution plan, select a tree step and use **Details** to view its **Properties** or **Predicates**.

Use **Tools → Schema Diagram** to view tables and their foreign-key relationships for the schema selected in **Object List**. Select tables in the diagram sidebar to rearrange the view automatically. Drag the canvas to pan, scroll to zoom, or use **Fit** to frame the selection. Use **Locate** to center a table and read its comments and column details. Click a table or column in the diagram to open the same details. The diagram uses a separate read-only connection to load metadata and keeps the selection and layout in memory until you close the window.

Use the toolbar to choose automatic column previews, all columns, key columns, or table names. Zoom keeps the chosen set of columns. Double-click a table on the canvas to enlarge it and show all its columns. Right-click a table on the canvas or in the sidebar for its column, visibility, and relationship actions.

Connectors follow foreign keys to their referenced columns and show cardinality at both ends. In dense diagrams, select or hover a table to see its incoming and outgoing links. The **Relationships** tab includes hidden neighbors. Select a neighbor to reveal and locate it, or select **FK** to read the constraint name and its column mappings.

Use **File → Compare Worksheet** to compare the current text to its saved file, another tab, or a file on disk. **Print Preview** and **Print** are available from the **File** and **Grid** menus. The preview and PDF export use the same pagination as the printer queue. On macOS and Linux, printer discovery and submission use CUPS.

**Tools → Keyboard Shortcuts** loads the classic keymaps or imports a custom `.keymap` file for supported commands. Use **Tools → Application Launcher** to open a classic `sqlt-launcher.xml` configuration. The launcher also accepts `--launcher --config FILE -- ARGUMENTS` on the command line. File context menus can open TortoiseGit and TortoiseSVN dialogs on Windows or display status, diff, history, and blame from installed command-line clients. [TortoiseGit automation](https://tortoisegit.org/docs/tortoisegit/tgit-automation.html) · [TortoiseSVN automation](https://tortoisesvn.net/docs/release/TortoiseSVN_en/tsvn-automation.html)

Use **Text/Format → Format SQL** to format a worksheet or selection. Hold **Shift** when choosing the command to open formatting settings. Expand **PL/SQL blank lines** to adjust spacing around declarations, subprograms, control flow, DML, and comments. The Cell Viewer offers a native preview for supported HTML and XML values and copies the original cell text.

When formatting a PL/SQL selection, the formatter preserves unfinished expressions it cannot interpret and formats the surrounding statements it recognizes. **View → Code Outline** highlights and reveals the most specific statement or declaration at the worksheet cursor.

Use **Ctrl+]** to navigate between matching delimiters and SQL or PL/SQL block markers. **Ctrl+Shift+]** selects the range, and **Ctrl+K**, then **F**, opens the worksheet named at the cursor. Use **View → Code Folding** to collapse blocks. **Ctrl+Shift+V** (**Cmd+Shift+V** on macOS) pastes from the worksheet clipboard ring. Repeat the shortcut to cycle through the entries. Automatic closing and surrounding are configurable under **Tools → Settings**.

The classic two-key shortcuts use the physical **Ctrl** key on Windows, macOS, and Linux. After **Ctrl+Q**, press **L** for line numbers, **U** for the ruler, **M** for column markers, **Y** for the syntax gutter, **G** for indent guides, or **I** for visible spaces. The same options are in **View**.

In dialogs, **Tab** and **Shift+Tab** move between enabled controls. **Space** toggles a focused checkbox. Use the arrow keys to select a saved connection from the focused connection list. **Esc** closes the current dialog. In the worksheet, **Tab** and **Shift+Tab** continue to indent and unindent.

**Session → Configure Statistics** selects the classic counter list, all available counters, or a custom list. Measuring execution requires Oracle access to `V$MYSTAT` and `V$STATNAME`.

## Build and test

Install Rust with rustup. The repository pins its toolchain. Linux build packages are listed in the [build workflow](https://github.com/arthurhoch/sqltools-rust/blob/main/.github/workflows/build.yml).

```sh
cargo run --locked --release -- path/to/worksheet.sql
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

CI runs the integration tests against a disposable Oracle Free service. For a local run, set `SQLTOOLS_TEST_PORT` and `SQLTOOLS_TEST_PASSWORD` for a disposable `FREEPDB1` database with a `SQLTOOLS_TEST` account. Set `SQLTOOLS_TEST_EXT_DIRECTORY` to the name of an Oracle directory object that grants that account `READ` for the external-table test.

```sh
cargo test --locked --test oracle_live -- --ignored
```

Run the credential-store check on an unlocked desktop. It creates and removes a synthetic password.

```sh
cargo test --locked --lib ui::dialogs::connection::tests -- --ignored
```

The [compatibility report](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/compatibility.md) covers differences from SQLTools 2.0. The [original TODO review](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/original-todo.md) tracks items from the build 41 source archive. The [release instructions](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/releases.md) describe publishing. The five [project skills](https://github.com/arthurhoch/sqltools-rust/tree/main/.agents/skills) come from DB MCP.

SQLTools Rust is licensed under [GPLv3](LICENSE). The [original SQLTools](https://www.sqltools.net/sqltools.html) was written by Aleksey Kochetov and contributors.

## ARHOCH Developer Tools

This project is part of the ARHOCH developer ecosystem — practical tools built for software engineers.

Explore more developer tools at [https://dev.arhoch.com](https://dev.arhoch.com).

## Support the project

If you find this project useful, you can support its development on [Buy Me a Coffee](https://buymeacoffee.com/arthurhoch).
