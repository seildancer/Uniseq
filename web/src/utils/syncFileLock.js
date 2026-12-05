const editorsByFile = new Map();
const locksByFile = new Map();
const listeners = new Set();
let lastFinishedLockId = 0;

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

export function canEditSyncFile(root, pageId) {
  const key = fileKey(root, pageId);
  return editorsByFile.get(key)?.ready === true && !locksByFile.has(key);
}

export function registerSyncEditor(root, pageId, editor, connection) {
  const key = fileKey(root, pageId);
  let registration = editorsByFile.get(key);
  if (!registration) {
    const args = { root: root.replace(/\\/g, "/"), pageId, editorId: crypto.randomUUID() };
    registration = { editors: new Set(), ready: false, args };
    editorsByFile.set(key, registration);
    registration.pending = connection.register(args).then(async ({ lock, revision }) => {
      if (editorsByFile.get(key) !== registration) return;
      if (lock && lock.id > lastFinishedLockId && lock.id > (locksByFile.get(key) ?? 0)) {
        locksByFile.set(key, lock.id);
      }
      if (!locksByFile.has(key)) {
        await Promise.all(Array.from(registration.editors, (entry) => entry.ensureCurrent?.(revision)));
      }
      if (editorsByFile.get(key) !== registration) return;
      registration.ready = true;
      notify();
    }).catch(console.error);
  }
  registration.editors.add(editor);
  return async () => {
    try {
      await editor.save();
    } finally {
      registration.editors.delete(editor);
      if (!registration.editors.size) {
        editorsByFile.delete(key);
        await registration.pending;
        await connection.unregister(registration.args).catch(console.error);
      }
    }
  };
}

export async function prepareSyncFile({ root, page_id: pageId, id }) {
  const key = fileKey(root, pageId);
  if (id <= lastFinishedLockId) return false;
  const editors = editorsByFile.get(key)?.editors ?? [];
  if (Array.from(editors).some((editor) => editor.canPrepare?.() === false)) return false;
  locksByFile.set(key, id);
  notify();
  for (const editor of editors) {
    if (!(await editor.save(true))) return false;
  }
  return locksByFile.get(key) === id;
}

export async function finishSyncFile({ root, page_id: pageId, id, changed }, refresh) {
  lastFinishedLockId = Math.max(lastFinishedLockId, id);
  const key = fileKey(root, pageId);
  const currentLock = locksByFile.get(key);
  if (currentLock !== id) {
    if (!changed || currentLock > id || !editorsByFile.has(key)) return;
    // A file can finish while a newly mounted editor is waiting for its registration.
    locksByFile.set(key, id);
    notify();
  }
  try {
    if (changed) {
      const results = await Promise.allSettled([
        refresh(),
        ...Array.from(editorsByFile.get(key)?.editors ?? [], (editor) => editor.reload?.()),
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
