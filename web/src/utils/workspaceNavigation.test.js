import test from "node:test";
import assert from "node:assert/strict";
import { readWorkspaceNavigation, writeWorkspaceNavigation } from "./workspaceNavigation.js";

const firstRoot = "C:/notes/first";
const secondRoot = "C:/notes/second";
const today = { kind: "stream_dual", dateName: "2026_12_11" };
const page = { kind: "page", pageId: "pages:Release notes/Shipping" };
const streams = ["journals", "diary", "work"];
const historicalDate = "2024_02_29";

function fixture() {
  const settings = new Map();
  const storage = {
    getItem: (key) => settings.get(key) ?? null,
    setItem: (key, value) => settings.set(key, value),
  };
  const save = (root, selection, lastStreamDate = historicalDate) =>
    writeWorkspaceNavigation(storage, root, selection, lastStreamDate);
  const restore = (root, pages = [{ page_id: page.pageId, location: "pages" }], streamNames = streams) =>
    readWorkspaceNavigation(storage, root, pages, streamNames, today);
  return { storage, save, restore };
}

test("remembers workspace selections independently and keeps the page calendar date", () => {
  const { save, restore } = fixture();
  const single = { kind: "stream_single", streamName: "work", dateName: historicalDate };
  save(firstRoot, page);
  assert.deepEqual(restore(secondRoot), { selection: today, lastStreamDate: today.dateName });
  save(secondRoot, single);
  assert.deepEqual(restore(firstRoot), { selection: page, lastStreamDate: historicalDate });
  assert.deepEqual(restore(secondRoot), { selection: single, lastStreamDate: historicalDate });
});

test("finds the same Windows workspace when the open path uses different separators", () => {
  const { save, restore } = fixture();
  save("c:\\notes/first", page);
  assert.deepEqual(restore(firstRoot), { selection: page, lastStreamDate: historicalDate });
});

test("opens the default view when the saved page was removed", () => {
  const { save, restore } = fixture();
  const otherPage = { page_id: "pages:Other", location: "pages" };
  save(firstRoot, page);
  assert.deepEqual(restore(firstRoot, [otherPage]), { selection: today, lastStreamDate: today.dateName });
});

test("keeps a selected stream date even when no note exists for it", () => {
  const { save, restore } = fixture();
  const dual = { kind: "stream_dual", dateName: historicalDate };
  const single = { kind: "stream_single", streamName: "work", dateName: historicalDate };
  save(firstRoot, dual, "2024_03_01");
  save(secondRoot, single);
  assert.deepEqual(restore(firstRoot, []), { selection: dual, lastStreamDate: historicalDate });
  assert.deepEqual(restore(secondRoot, []), { selection: single, lastStreamDate: historicalDate });
  assert.deepEqual(restore(secondRoot, [], ["journals", "diary"]), {
    selection: dual,
    lastStreamDate: historicalDate,
  });
});

test("falls back for malformed storage, unavailable storage, and invalid dates", () => {
  const { storage, save, restore } = fixture();
  const fallback = { selection: today, lastStreamDate: today.dateName };
  storage.setItem("workspaceNavigation:" + firstRoot, "{");
  assert.deepEqual(restore(firstRoot), fallback);
  save(firstRoot, { kind: "stream_dual", dateName: "2026_02_29" });
  assert.deepEqual(restore(firstRoot), fallback);

  const unavailable = {
    getItem() { throw new Error("cannot read"); },
    setItem() { throw new Error("cannot write"); },
  };
  assert.deepEqual(readWorkspaceNavigation(unavailable, firstRoot, [], [], today), fallback);
  assert.doesNotThrow(() => writeWorkspaceNavigation(unavailable, firstRoot, page, historicalDate));
});
