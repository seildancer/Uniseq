import { test } from "node:test";
import assert from "node:assert/strict";
import {
  canEditSyncFile,
  finishSyncFile,
  isSyncFileLocked,
  prepareSyncFile,
  registerSyncEditor,
} from "./syncFileLock.js";

const connection = {
  register: async () => ({ lock: null, revision: null }),
  unregister: async () => {},
};

test("sync waits for the affected editor to save and reload before unlocking", async () => {
  const root = "C:/test";
  const pageId = "pages:A";
  const event = { root, page_id: pageId, id: 1 };
  const save = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  const unregister = registerSyncEditor("C:\\test", pageId, { save: () => save.promise }, connection);
  let ready = false;
  const preparing = prepareSyncFile(event).then((result) => { ready = result; });
  assert.equal(isSyncFileLocked(root, pageId), true);
  assert.equal(isSyncFileLocked(root, "pages:B"), false);
  await Promise.resolve();
  assert.equal(ready, false);
  save.resolve(true);
  await preparing;
  assert.equal(ready, true);

  const finishing = finishSyncFile({ ...event, changed: true }, () => refresh.promise);
  assert.equal(isSyncFileLocked(root, pageId), true);
  refresh.resolve();
  await finishing;
  assert.equal(isSyncFileLocked(root, pageId), false);
  await unregister();
});

test("sync defers a file if the editor cannot save its draft", async () => {
  const event = { root: "/test", page_id: "pages:A", id: 2 };
  const unregister = registerSyncEditor(event.root, event.page_id, { save: async () => false }, connection);
  assert.equal(await prepareSyncFile(event), false);
  await finishSyncFile(event, () => assert.fail("a deferred file must not be reloaded"));
  assert.equal(isSyncFileLocked(event.root, event.page_id), false);
  await unregister();
});

test("an editor opened during sync waits for the current lock and reloads before editing", async () => {
  const event = { root: "/test", page_id: "pages:Late", id: 3, changed: true };
  const registration = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  const unregister = registerSyncEditor(event.root, event.page_id, { save: async () => true }, {
    ...connection,
    register: () => registration.promise,
  });
  assert.equal(canEditSyncFile(event.root, event.page_id), false);

  const finishing = finishSyncFile(event, () => refresh.promise);
  registration.resolve({ lock: event, revision: null });
  await Promise.resolve();
  assert.equal(canEditSyncFile(event.root, event.page_id), false);

  refresh.resolve();
  await finishing;
  assert.equal(canEditSyncFile(event.root, event.page_id), true);
  await unregister();
});

test("an editor with a stale snapshot stays read-only until it refreshes", async () => {
  const event = { root: "/test", page_id: "pages:Stale" };
  const refresh = Promise.withResolvers();
  const verify = Promise.withResolvers();
  const revision = { content_hash: "42", len_bytes: 2 };
  const unregister = registerSyncEditor(event.root, event.page_id, {
    save: async () => true,
    ensureCurrent: async (snapshot) => {
      verify.resolve(snapshot);
      await refresh.promise;
    },
  }, {
    ...connection,
    register: async () => ({ lock: null, revision }),
  });
  assert.deepEqual(await verify.promise, revision);
  assert.equal(canEditSyncFile(event.root, event.page_id), false);
  refresh.resolve();
  await new Promise(setImmediate);
  assert.equal(canEditSyncFile(event.root, event.page_id), true);
  await unregister();
});
