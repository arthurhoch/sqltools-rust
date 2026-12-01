# Changelog

## Unreleased

- Restored Cascade, horizontal and vertical tiling, Open Files, worksheet switching, and workbook tab context menus.
- Added search, stable sorting, and disjoint record selection to query results. Copy and export follow the displayed order. The Cell Viewer previews text-oriented HTML and XML locally.
- Added individual cell selection and a drag preview. Delimited and markup exports retain selected column positions.
- Added a token-aware formatter for common SQL and PL/SQL constructs, including compound triggers and complete statements selected inside a PL/SQL unit. Formatting preferences are available through Text/Format.
- Added matching-token navigation, automatic closing and surrounding, template tooltips, and opening a worksheet path from the cursor.
- Added the Properties panel, package members and overloads, table and index partition metadata, type attributes, and LOB storage details to Object Viewer.
- Added external table metadata and recycle bin space totals by object. Object browsing uses DBA views when available.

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
