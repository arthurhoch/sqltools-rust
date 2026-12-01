# Changelog

## 0.2.0-beta.1

- Added rectangular worksheet selections and editing, a split worksheet view, and the corresponding classic key bindings.
- Added interactive SQL*Plus substitution, the connection variables `_USER` and `_CONNECT_IDENTIFIER`, and an expandable Explain Plan tree. Script scanning now stops at the cursor.
- Restored grid copy and export formats, row and column selections, and drag-and-drop to the worksheet. The grid draws only visible cells.
- Added classic workspace and snapshot writing, workspace locking, and protection against overwriting a file changed on disk.
- Added tag-driven releases with six desktop targets, checksums, and provenance attestations.

This is a compatibility preview. See [remaining differences](https://github.com/arthurhoch/sqltools-rust/blob/v0.2.0-beta.1/docs/compatibility.md).

## 0.1.0

- First native port of the Oracle worksheet, object browser, and result grid from SQLTools 2.0.
- Built for Windows x64, Linux x64, and macOS x64 and ARM64.
