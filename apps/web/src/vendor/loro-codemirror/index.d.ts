import { type Extension } from "@codemirror/state";
import { Awareness, EphemeralStore, LoroDoc, LoroText, UndoManager } from "loro-crdt";
import { type UserState, type AwarenessState } from "./awareness.ts";
import { defaultGetTextFromDoc } from "./utils.ts";
import { type EphemeralState } from "./ephemeral.ts";
export { getCursorEphemeralKey, getUserEphemeralKey } from "./ephemeral.ts";
export { undo, redo } from "./undo.ts";
export type { UserState, AwarenessState, EphemeralState };
export { defaultGetTextFromDoc as getTextFromDoc };
/**
 * It is used to sync the document with the remote users.
 *
 * @param doc - LoroDoc instance
 * @returns Extension
 */
export declare const LoroSyncPlugin: (doc: LoroDoc, getTextFromDoc?: (doc: LoroDoc) => LoroText) => Extension;
/**
 * @deprecated Use LoroEphemeralPlugin instead
 * LoroAwarenessPlugin is a plugin that adds awareness to the editor.
 * It is used to sync the cursor position and selection of the editor with the remote users.
 *
 * @param doc - LoroDoc instance
 * @param awareness - Awareness instance
 * @param user - User info
 * @param getUserId - Function to get the user id. If not provided, the doc's peerId will be used.
 * @returns Extension[]
 */
export declare const LoroAwarenessPlugin: (doc: LoroDoc, awareness: Awareness, user: UserState, getUserId?: () => string, getTextFromDoc?: (doc: LoroDoc) => LoroText) => Extension[];
/**
 * LoroEphemeralPlugin is a plugin that adds ephemeral to the editor.
 * It is used to sync the cursor position and selection of the editor with the remote users.
 *
 * @param doc - LoroDoc instance
 * @param ephemeral - EphemeralStore instance
 * @param user - User info
 * @param getTextFromDoc - Function to get the text from the doc. If not provided, the defaultGetTextFromDoc will be used.
 * @returns Extension[]
 */
export declare const LoroEphemeralPlugin: (doc: LoroDoc, ephemeral: EphemeralStore, user: UserState, getTextFromDoc?: (doc: LoroDoc) => LoroText) => Extension[];
/**
 * LoroUndoPlugin is a plugin that adds undo/redo to the editor.
 *
 * @param doc - LoroDoc instance
 * @param undoManager - UndoManager instance
 * @returns Extension[]
 */
export declare const LoroUndoPlugin: (doc: LoroDoc, undoManager: UndoManager, getTextFromDoc?: (doc: LoroDoc) => LoroText) => Extension[];
export declare function LoroExtensions(doc: LoroDoc, ephemeral?: {
    user: UserState;
    ephemeral: EphemeralStore;
}, undoManager?: UndoManager, getTextFromDoc?: (doc: LoroDoc) => LoroText): Extension;
