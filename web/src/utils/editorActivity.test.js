import { test } from "node:test";
import assert from "node:assert/strict";
import { trackEditorActivity } from "./editorActivity.js";

function setup(save = async () => true) {
  const registered = new Set();
  const activity = trackEditorActivity({
    root: "C:/workspace",
    pageId: "pages:A",
    register: async ({ editorId }) => { registered.add(editorId); },
    unregister: async ({ editorId }) => { registered.delete(editorId); },
    save,
    refresh: async () => {},
  });
  return { activity, registered };
}

test("an unfocused mounted editor is not registered until it gets the cursor", async () => {
  const { activity, registered } = setup();
  assert.equal(registered.size, 0);
  activity.focus();
  assert.equal(registered.size, 1);
  await activity.blur();
  assert.equal(registered.size, 0);
});

test("blur retains the registration until the local save completes", async () => {
  const save = Promise.withResolvers();
  const { activity, registered } = setup(() => save.promise);
  activity.focus();
  const blur = activity.blur();
  await Promise.resolve();
  assert.equal(registered.size, 1);
  save.resolve(true);
  await blur;
  assert.equal(registered.size, 0);
});

test("a completed blur save cannot unregister an editor that regained focus", async () => {
  const save = Promise.withResolvers();
  const { activity, registered } = setup(() => save.promise);
  activity.focus();
  const blur = activity.blur();
  await Promise.resolve();
  activity.focus();
  save.resolve(true);
  await blur;
  assert.equal(registered.size, 1);
  await activity.close();
  assert.equal(registered.size, 0);
});

test("an unsuccessful blur save leaves the mounted draft protected", async () => {
  const { activity, registered } = setup(async () => false);
  activity.focus();
  await activity.blur();
  assert.equal(registered.size, 1);
  await activity.close();
  assert.equal(registered.size, 0);
});

test("editing waits for both registration and snapshot refresh", async () => {
  const registration = Promise.withResolvers();
  const refresh = Promise.withResolvers();
  const snapshot = { content_hash: "updated", len_bytes: 10 };
  const activity = trackEditorActivity({
    root: "C:/workspace",
    pageId: "pages:A",
    register: () => registration.promise,
    unregister: async () => {},
    save: async () => true,
    refresh: (revision) => {
      assert.deepEqual(revision, snapshot);
      return refresh.promise;
    },
  });
  const ready = activity.focus();
  let entered = false;
  void ready.then((allowed) => { entered = allowed; });
  registration.resolve(snapshot);
  await Promise.resolve();
  assert.equal(entered, false);
  refresh.resolve(true);
  assert.equal(await ready, true);
  await activity.close();
});

test("an out-of-date snapshot releases the registration and allows retry", async () => {
  const registered = new Set();
  let current = false;
  const activity = trackEditorActivity({
    root: "C:/workspace",
    pageId: "pages:A",
    register: async ({ editorId }) => { registered.add(editorId); },
    unregister: async ({ editorId }) => { registered.delete(editorId); },
    save: async () => true,
    refresh: async () => current,
  });
  assert.equal(await activity.focus(), false);
  assert.equal(registered.size, 0);
  current = true;
  assert.equal(await activity.focus(), true);
  assert.equal(registered.size, 1);
  await activity.close();
});
