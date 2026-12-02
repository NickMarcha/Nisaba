import { EditorSelection, StateEffect, StateField, } from "@codemirror/state";
import { EditorView, ViewUpdate } from "@codemirror/view";
import { Cursor, LoroDoc, LoroText, UndoManager, } from "loro-crdt";
import { loroSyncAnnotation } from "./sync.js";
export const undoEffect = StateEffect.define();
export const redoEffect = StateEffect.define();
export const undoManagerStateField = StateField.define({
    create(state) {
        return undefined;
    },
    // NISABA PATCH (fix 1): upstream runs undoManager.undo() here, inside a
    // state update. Loro emits the undo's events synchronously, so the listener
    // below dispatches while this update is still running, CodeMirror throws
    // ("No tile at position") and the view drifts from the doc. The `undo` and
    // `redo` commands now call the UndoManager directly instead.
    update(value) {
        return value;
    },
});
export class UndoPluginValue {
    constructor(view, doc, undoManager, getTextFromDoc) {
        this.view = view;
        this.doc = doc;
        this.undoManager = undoManager;
        this.getTextFromDoc = getTextFromDoc;
        this.lastSelection = {
            anchor: undefined,
            head: undefined,
        };
        this.sub = doc.subscribe((e) => {
            if (e.origin !== "undo")
                return;
            for (let { diff, target } of e.events) {
                const text = this.getTextFromDoc(this.doc);
                // NISABA PATCH (fix 2): `continue`, not `return`, as in sync.js.
                if (diff.type !== "text")
                    continue;
                if (target !== text.id)
                    continue;
                let changes = [];
                let pos = 0;
                const textDiff = diff.diff;
                for (const delta of textDiff) {
                    if (delta.insert) {
                        changes.push({
                            from: pos,
                            to: pos,
                            insert: delta.insert,
                        });
                    }
                    else if (delta.delete) {
                        changes.push({
                            from: pos,
                            to: pos + delta.delete,
                        });
                        pos += delta.delete;
                    }
                    else if (delta.retain != null) {
                        pos += delta.retain;
                    }
                }
                this.view.dispatch({
                    changes,
                    annotations: [loroSyncAnnotation.of("undo")],
                });
            }
        });
        this.undoManager.setOnPop((isUndo, value, counterRange) => {
            var _a, _b;
            const anchor = (_a = value.cursors[0]) !== null && _a !== void 0 ? _a : undefined;
            const head = (_b = value.cursors[1]) !== null && _b !== void 0 ? _b : undefined;
            if (!anchor)
                return;
            setTimeout(() => {
                const anchorPos = this.doc.getCursorPos(anchor).offset;
                const headPos = head
                    ? this.doc.getCursorPos(head).offset
                    : anchorPos;
                const selection = EditorSelection.single(anchorPos, headPos);
                this.view.dispatch({
                    selection,
                    effects: [EditorView.scrollIntoView(selection.ranges[0])],
                });
            }, 0);
        });
        this.undoManager.setOnPush((isUndo, counterRange) => {
            const cursors = [];
            let selection = this.lastSelection;
            if (!isUndo) {
                const stateSelection = this.view.state.selection.main;
                selection.anchor = this.getTextFromDoc(this.doc).getCursor(stateSelection.anchor);
                selection.head = this.getTextFromDoc(this.doc).getCursor(stateSelection.head);
            }
            if (selection.anchor) {
                cursors.push(selection.anchor);
            }
            if (selection.head) {
                cursors.push(selection.head);
            }
            return {
                value: null,
                cursors,
            };
        });
    }
    update(update) {
        if (update.selectionSet) {
            this.lastSelection = {
                anchor: this.getTextFromDoc(this.doc).getCursor(update.state.selection.main.anchor),
                head: this.getTextFromDoc(this.doc).getCursor(update.state.selection.main.head),
            };
        }
    }
    destroy() {
        var _a;
        (_a = this.sub) === null || _a === void 0 ? void 0 : _a.call(this);
        this.sub = undefined;
    }
}
// NISABA PATCH (fix 1): run the UndoManager outside any CodeMirror update. Its
// events reach the listener in UndoPluginValue, which dispatches the changes.
export const undo = (view) => {
    const um = view.state.field(undoManagerStateField, false);
    if (um && um.canUndo())
        um.undo();
    return true;
};
export const redo = (view) => {
    const um = view.state.field(undoManagerStateField, false);
    if (um && um.canRedo())
        um.redo();
    return true;
};
export const undoKeyMap = [
    {
        key: "Mod-z",
        run: undo,
        preventDefault: true,
    },
    {
        key: "Mod-y",
        mac: "Mod-Shift-z",
        run: redo,
        preventDefault: true,
    },
    {
        key: "Mod-Shift-z",
        run: redo,
        preventDefault: true,
    },
];
