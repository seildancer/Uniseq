import { useLayoutEffect, useRef } from "react";
import { registerSyncEditor } from "../utils/syncFileLock";

export function useSyncEditorPersistence(root, pageId, flushRef, editorInput, onSyncReload) {
  const reloadRef = useRef(onSyncReload);
  reloadRef.current = onSyncReload;

  useLayoutEffect(() => {
    const unregister = registerSyncEditor(root, pageId, {
      canPrepare: () => !editorInput.current?.isComposing(),
      save: (forSync) => flushRef.current(forSync ? editorInput.current?.capture() : undefined),
      reload: () => reloadRef.current?.(),
    });
    return () => { void unregister(); };
  }, [root, pageId, flushRef, editorInput]);
}
