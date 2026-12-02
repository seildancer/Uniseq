import { test } from "node:test";
import assert from "node:assert/strict";
import {
  finishSyncFile,
  isSyncFileLocked,
  prepareSyncFile,
  registerSyncEditor,
} from "./syncFileLock.js";

test("sync waits for the affected editor to save and reload before unlocking", async () => {
  const root = "C:/test";
  const pageId = "pages:A";
  const event = { root, page_id: pageId, id: 1 };
  const save = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  const unregister = registerSyncEditor("C:\\test", pageId, { save: () => save.promise });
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
  const unregister = registerSyncEditor(event.root, event.page_id, { save: async () => false });
  assert.equal(await prepareSyncFile(event), false);
  await finishSyncFile(event, () => assert.fail("a deferred file must not be reloaded"));
  assert.equal(isSyncFileLocked(event.root, event.page_id), false);
  await unregister();
});
