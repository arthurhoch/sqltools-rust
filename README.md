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

The Oracle connection uses the [same thin driver as DB MCP](https://github.com/arthurhoch/db-mcp), without Oracle Instant Client. The desktop code is Rust. The driver links AWS-LC for TLS.

## Use the worksheet

Select **Session → Connect** for service name, SID, or TNS connections. Use **Save** to create a profile, **Update** to edit the selected profile, or **Import** to load a classic connection XML file. **Save password** stores the password in the system credential store when you save a profile or successfully connect. **Show** reveals the selected profile's saved password on demand. The preferences file stores a credential reference.

Use **Session → Reconnect** or **Ctrl+D**, then **E**, to open a fresh session with the last successful login. Finish any open transaction first. If authentication or initialization fails, the previous connection remains available. After a transport failure, reconnect and submit the worksheet statement again when appropriate.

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
| **Esc** | Request cancellation |

A text or column selection limits what is executed. Put a slash on its own line after a PL/SQL block. Commit and rollback apply to the open Oracle session. Oracle's implicit DDL commit rules still apply. Cancellation stops the script at the next driver boundary and can close an interactive prompt immediately. **Session → Abandon Connection** disconnects the worksheet immediately and retires the previous session in the background. Check the database for the outcome of a call that had already been sent.

Use **File → Workspace** to open or save classic `.oe-workspace` files. **Snapshot → Quick Save** writes a dated `.oe-snapshot` with the current tabs and edits. Use the **Grid** menu to copy or export query data. The object browser shows metadata, dependencies, source, and compiler errors, and can open Oracle-generated DDL in a new worksheet.

**View → Open Files** (**Alt+9**) lists worksheets by name. Its context menu can save, close, or copy the location of each worksheet. Use **Window** to cascade or tile worksheets and **Ctrl+Tab** to return to the previous worksheet. In a focused query result, **Ctrl+F** (**Cmd+F** on macOS) searches loaded rows, and **F3** and **Shift+F3** move between matches. Open a column heading's menu to sort the result.

Use **Copy As…** in the Query pane to copy selected cells or all fetched rows when there is no selection. Choose JSON, CSV, tab-delimited text, HTML, XML, or SQL and select which metadata to include. SQLTools suggests the table name for a query against a single named source. The table name is editable. JSON includes metadata and rows in separate fields. CSV and tab-delimited output put optional table and query information in leading records.

Double-click an object in Object List to open its dictionary properties, or use **Alt+2**. Object Viewer includes package members and their overloads, partition keys, partitions and subpartitions, type attributes, and LOB storage when applicable.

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
