import { useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { registerSyncEditor } from "../utils/syncFileLock";

const connection = {
  register: (args) => invoke("register_sync_editor", args),
  unregister: (args) => invoke("unregister_sync_editor", args),
};

export function useSyncEditorPersistence(root, pageId, flushRef, editorInput, snapshot) {
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;

  useLayoutEffect(() => {
    const unregister = registerSyncEditor(root, pageId, {
      canPrepare: () => !editorInput.current?.isComposing(),
      save: (forSync) => flushRef.current(forSync ? editorInput.current?.capture() : undefined),
      reload: () => snapshotRef.current.onSyncReload?.(),
      ensureCurrent: (localRevision) => {
        const { revision, onStaleSnapshot, onSyncReload } = snapshotRef.current;
        if (localRevision?.content_hash !== revision?.content_hash
          || localRevision?.len_bytes !== revision?.len_bytes) {
          return (onStaleSnapshot ?? onSyncReload)?.();
        }
      },
    }, connection);
    return () => { void unregister(); };
  }, [root, pageId, flushRef, editorInput]);
}
