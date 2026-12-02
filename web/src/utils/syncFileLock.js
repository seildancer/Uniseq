const editorsByFile = new Map();
const locksByFile = new Map();
const listeners = new Set();

function fileKey(root, pageId) {
  return JSON.stringify([root.replace(/\\/g, "/"), pageId]);
}

function notify() {
  for (const listener of listeners) listener();
}

export function subscribeToSyncFileLocks(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function isSyncFileLocked(root, pageId) {
  return locksByFile.has(fileKey(root, pageId));
}

export function registerSyncEditor(root, pageId, editor) {
  const key = fileKey(root, pageId);
  const editors = editorsByFile.get(key) ?? new Set();
  editorsByFile.set(key, editors);
  editors.add(editor);
  return async () => {
    try {
      await editor.save();
    } finally {
      editors.delete(editor);
      if (!editors.size) editorsByFile.delete(key);
    }
  };
}

export async function prepareSyncFile({ root, page_id: pageId, id }) {
  const key = fileKey(root, pageId);
  const editors = editorsByFile.get(key) ?? [];
  if (Array.from(editors).some((editor) => editor.canPrepare?.() === false)) return false;
  locksByFile.set(key, id);
  notify();
  for (const editor of editors) {
    if (!(await editor.save(true))) return false;
  }
  return locksByFile.get(key) === id;
}

export async function finishSyncFile({ root, page_id: pageId, id, changed }, refresh) {
  const key = fileKey(root, pageId);
  if (locksByFile.get(key) !== id) return;
  try {
    if (changed) {
      const results = await Promise.allSettled([
        refresh(),
        ...Array.from(editorsByFile.get(key) ?? [], (editor) => editor.reload?.()),
      ]);
      const failure = results.find((result) => result.status === "rejected");
      if (failure) throw failure.reason;
    }
  } finally {
    if (locksByFile.get(key) === id) {
      locksByFile.delete(key);
      notify();
    }
  }
}
