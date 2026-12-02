# loro-codemirror 0.3.3, patched

A copy of the built files (`dist/`) of [loro-codemirror](https://github.com/loro-dev/loro-codemirror) 0.3.3 (MIT, see `LICENSE`), with two fixes. Nisaba carries this copy until the fixes are released upstream; then delete this folder and depend on the package again.

The fixes are marked `NISABA PATCH` in the code. Both bugs were found in `spikes/loro-sync` (see its README, problems 1 and 2).

1. **Undo breaks the editor** (`undo.js`). Upstream calls `undoManager.undo()` inside a CodeMirror state-field update. Loro 1.19 emits the undo's events synchronously, so the plugin's own listener dispatches a transaction while the first one is still running. CodeMirror throws `No tile at position ...` and the view no longer matches the doc; every later remote change lands at the wrong offset. Fix: the `undo` and `redo` commands call the `UndoManager` directly, outside any update, and the state field only holds it.
2. **Body changes dropped when a batch also changes properties** (`sync.js` and `undo.js`). The import handler loops over the events of a batch and `return`s on the first event that is not the editor's text. Loro orders events by the order the receiving doc registered its containers, so once the page has read `props` before the editor bound `body`, a batch with a frontmatter change and a body change arrives map-first and the body change never reaches the view. Fix: `continue` instead of `return`, and start the change offsets at 0 for each event.

The end-to-end tests in `apps/web/tests` cover both (checks A4 and C2c).

Upstream PRs have not been opened yet.
