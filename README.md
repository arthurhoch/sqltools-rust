# SQLTools Rust

SQLTools is a native Oracle worksheet and object browser for Windows, macOS, and Linux. This port keeps the SQLTools 2.0 toolbar icons, worksheet shortcuts, editor ruler, and result panes. It uses Courier New for worksheets and Verdana for grids when those fonts are installed. Set `SQLTOOLS_FONTS_DIR` to use fonts from an additional directory.

## Install

Download the archive for your platform from [Releases](https://github.com/arthurhoch/sqltools-rust/releases). Each release includes packages for x64 and ARM64 on Windows, macOS, and Linux, plus `SHA256SUMS`. The macOS app is ad hoc signed. Linux needs an X11 or Wayland session with OpenGL and an XDG desktop portal for file dialogs.

The Oracle connection uses the [same thin driver as DB MCP](https://github.com/arthurhoch/db-mcp), without Oracle Instant Client. The desktop code is Rust. The driver links AWS-LC for TLS.

## Use the worksheet

Select **Session → Connect** for service name, SID, or TNS connections. Use **Save** to store a profile or **Import Profiles** to load a classic connection XML file. Saved profiles omit passwords.

| Shortcut | Action |
| --- | --- |
| **F10** or **Ctrl+Enter** | Execute the statement at the cursor |
| **F5** | Execute the worksheet |
| **Ctrl+F5** | Execute from the cursor |
| **F9** | Explain the current statement |
| **F11** | Query the selected object |
| **F12** | Open the Object Viewer |
| **Esc** | Request cancellation |

A text or column selection limits what is executed. Put a slash on its own line after a PL/SQL block. Commit and rollback apply to the open Oracle session. Oracle's implicit DDL commit rules still apply. Cancellation stops the script at the next driver boundary and can cancel a substitution prompt immediately.

Use **File → Workspace** to open or save classic `.oe-workspace` files. **Snapshot → Quick Save** writes a dated `.oe-snapshot` with the current tabs and edits. Use the **Grid** menu to copy or export query data. The object browser shows metadata, dependencies, source, and compiler errors, and can open Oracle-generated DDL in a new worksheet.

**View → Open Files** (**Alt+9**) lists worksheets by name. Its context menu can save, close, or copy the location of each worksheet. Use **Window** to cascade or tile worksheets and **Ctrl+Tab** to return to the previous worksheet. In a focused query result, **Ctrl+F** (**Cmd+F** on macOS) searches loaded rows, and **F3** and **Shift+F3** move between matches. Open a column heading's menu to sort the result.

Double-click an object in Object List to open its dictionary properties, or use **Alt+2**. Object Viewer includes package members and their overloads, partition keys, partitions and subpartitions, type attributes, and LOB storage when applicable.

Use **Text/Format → Format SQL** to format a worksheet or selection. Hold **Shift** when choosing the command to open formatting settings. The Cell Viewer offers a native preview for supported HTML and XML values and copies the original cell text.

Use **Ctrl+]** to navigate between matching delimiters and SQL or PL/SQL block markers. **Ctrl+Shift+]** selects the range, and **Ctrl+K**, then **F**, opens the worksheet named at the cursor. Automatic closing and surrounding are configurable under **Tools → Settings**.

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

The [compatibility report](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/compatibility.md) covers differences from SQLTools 2.0. The [original TODO review](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/original-todo.md) tracks items from the build 41 source archive. The [release instructions](https://github.com/arthurhoch/sqltools-rust/blob/main/docs/releases.md) describe publishing. The five [project skills](https://github.com/arthurhoch/sqltools-rust/tree/main/.agents/skills) come from DB MCP.

SQLTools Rust is licensed under [GPLv3](LICENSE). The [original SQLTools](https://www.sqltools.net/sqltools.html) was written by Aleksey Kochetov and contributors.
