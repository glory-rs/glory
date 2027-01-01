# Editing structured documents with Glory

Keep the authoritative document in the application. Use `glory::render::RichWindow` to expose a contiguous region of editable paragraphs and `glory::ui::rich_editor().window(...)` to accept or veto user edits. The example in the builder documentation runs as a doctest.

## Layout and identity

1. Start at a visible source index. Call `RichWindow::at` on a slice of `RichPart<T>` or `RichWindow::project` with an iterator of borrowed canonical blocks starting there. Stop the iterator before any object or application layout boundary.
2. Render the returned window and advance to `window.range().end`. An iterator may probe a block that does not fit. Resume from the returned index. A normal window reserves half of each finite editor budget for typing and pasting. One larger valid paragraph can occupy a window by itself. Split an oversized paragraph in the application or show a read-only fallback.
3. At an object, mount the application's own widget and advance past that object. For example, a figure uses an image widget, a page break uses a layout boundary, and a table can compose separate editors in its cells. Objects never become editable HTML. Keep IDs, formatting beyond RichMarks, and object payloads in the application.
4. Keep the focused editor mounted during composition. Use stable keys for neighboring widgets. When an insertion changes indices, remap later windows before accepting further input from them. Remount after a document switch or an external change of identity. Check the application's source generation in the commit callback if equal-looking paragraphs have distinct identities.

## Editing and history

The callback receives a proposed block splice with absolute source indices. Validate the source and update it before returning true. Returning false restores the accepted editor value. The widget checks node revisions and waits for composition to end. A program write to the live editor takes precedence over a pending callback result.

Use `removed()` and `inserted()` with a rope or indexed source. The convenience `apply` and `undo` methods validate the projected text and splice a Vec. An insertion that shifts later items in a Vec costs time proportional to the tail. Retain only as much history as the application can afford. Each change shares two bounded editor snapshots.

Block indices in `RichSelection` count objects. Offsets within a block are UTF-16 code units. Convert local selections with `to_source` and restore them with `to_local`. `unchanged_edges` compares text and marks at the edges of the affected blocks. It helps retain host-specific run metadata. Equal text can have multiple edit histories, so a snapshot diff cannot recover original typing intent.

Use `format` and `replace` for toolbar operations. Apply the change to the source, call `Scope::set_rich_document` with the updated window, then restore its local selection if needed. A selection can span paragraphs inside a window. Selection across independent editors, deleting embedded objects and joining windows are application operations. The API rejects out-of-window positions and offsets inside surrogate pairs.
