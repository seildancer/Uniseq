import test from "node:test";
import assert from "node:assert/strict";
import {
  buildVisibleStreamDates,
  dateHasAnyStreamContent,
  dateHasContentForSelection,
  isDiaryStream,
  orderStreamNamesForDisplay,
  readDualStreamNames,
  readSelectedStreamDate,
  selectionForCalendarDate,
  selectionForPageId,
  EMPTY_STREAM_RELOADS,
  updateStreamReloads,
  streamDateVisibility,
  streamPageExists,
  streamPageId,
} from "./streamWorkspace.js";

test("readSelectedStreamDate preserves the last stream date outside stream mode", () => {
  assert.equal(
    readSelectedStreamDate({ kind: "page", pageId: "pages:A" }, "2026_05_10"),
    "2026_05_10",
  );
  assert.equal(
    readSelectedStreamDate({ kind: "stream_dual", dateName: "2026_05_11" }, "2026_05_10"),
    "2026_05_11",
  );
  assert.equal(
    readSelectedStreamDate({ kind: "stream_single", streamName: "diary", dateName: "2026_05_12" }, "2026_05_10"),
    "2026_05_12",
  );
});

test("streamPageId and streamPageExists resolve single-stream backing ids", () => {
  const streamPagesByDate = new Map([
    ["2026_05_14", new Set(["diary", "journals"])],
  ]);

  assert.equal(streamPageId("diary", "2026_05_14"), "stream:diary/2026_05_14");
  assert.equal(streamPageExists(streamPagesByDate, "2026_05_14", "diary"), true);
  assert.equal(streamPageExists(streamPagesByDate, "2026_05_14", "logs"), false);
});

test("selectionForCalendarDate preserves the active stream mode when possible", () => {
  assert.deepEqual(
    selectionForCalendarDate({ kind: "stream_dual", dateName: "2026_05_10" }, "2026_05_14"),
    { kind: "stream_dual", dateName: "2026_05_14" },
  );
  assert.deepEqual(
    selectionForCalendarDate({ kind: "stream_single", streamName: "diary", dateName: "2026_05_10" }, "2026_05_14"),
    { kind: "stream_single", streamName: "diary", dateName: "2026_05_14" },
  );
  assert.deepEqual(
    selectionForCalendarDate({ kind: "page", pageId: "pages:A" }, "2026_05_14"),
    { kind: "stream_dual", dateName: "2026_05_14" },
  );
});

test("stream date content checks follow the active stream mode", () => {
  const streamPagesByDate = new Map([
    ["2026_05_14", new Set(["diary"])],
    ["2026_05_15", new Set(["journals", "diary"])],
  ]);

  assert.equal(
    dateHasAnyStreamContent(streamPagesByDate, "2026_05_14", ["journals", "logs"]),
    false,
  );
  assert.equal(
    dateHasAnyStreamContent(streamPagesByDate, "2026_05_15", ["journals", "logs"]),
    true,
  );
  assert.equal(
    dateHasContentForSelection(
      { kind: "stream_single", streamName: "journals", dateName: "2026_05_14" },
      "2026_05_14",
      streamPagesByDate,
      ["journals", "diary"],
    ),
    false,
  );
  assert.equal(
    dateHasContentForSelection(
      { kind: "stream_dual", dateName: "2026_05_14" },
      "2026_05_14",
      streamPagesByDate,
      ["journals", "diary"],
    ),
    true,
  );
});

test("hiding empty dates keeps both today and an empty selection in either date order", () => {
  const today = "2026_05_14";
  for (const selectedDate of ["2026_05_10", today, "2026_05_18"]) {
    const visibility = streamDateVisibility({
      selectedDate, today, streamPagesByDate: new Map(), streamNames: ["journals"], hideEmptyDates: true,
    });
    const dates = [selectedDate, today].sort();
    assert.equal(visibility.earliestDateName, dates[0]);
    assert.equal(visibility.latestDateName, dates[1]);
    assert.deepEqual(visibility.includedDates, new Set(dates));
  }
});

test("the empty date filter keeps today alongside content from the displayed streams only", () => {
  const options = {
    selectedDate: "2026_05_10",
    today: "2026_05_14",
    streamPagesByDate: new Map([
      ["2026_05_09", new Set(["journals"])],
      ["2026_05_12", new Set(["work"])],
      ["2026_05_17", new Set(["diary"])],
    ]),
    streamNames: ["journals", "diary"],
    hideEmptyDates: true,
  };
  assert.deepEqual(streamDateVisibility(options), {
    earliestDateName: "2026_05_09",
    latestDateName: "2026_05_17",
    includedDates: new Set(["2026_05_09", "2026_05_10", "2026_05_14", "2026_05_17"]),
  });
  assert.deepEqual(streamDateVisibility({ ...options, streamNames: ["journals"] }), {
    earliestDateName: "2026_05_09",
    latestDateName: "2026_05_14",
    includedDates: new Set(["2026_05_09", "2026_05_10", "2026_05_14"]),
  });
  assert.deepEqual(streamDateVisibility({ ...options, hideEmptyDates: false }), {
    earliestDateName: null,
    latestDateName: "2026_05_17",
    includedDates: null,
  });
});

test("today stays in date order even outside the loaded range, with either toggle setting", () => {
  const range = ["2026_05_03", "2026_05_02", "2026_05_01"];
  for (const today of ["2026_04_01", "2026_05_02", "2026_06_01"]) {
    const included = new Set([today, "2026_05_01"]);
    assert.deepEqual(buildVisibleStreamDates(range, included, today), [...included].sort().reverse());
    assert.deepEqual(buildVisibleStreamDates(range, null, today), [...new Set([...range, today])].sort().reverse());
  }
});

test("a midnight rollover keeps the focused empty editor until blur", () => {
  const range = ["2026_05_15", "2026_05_14", "2026_05_13"];
  const included = new Set(["2026_05_15", "2026_05_13"]);
  assert.deepEqual(buildVisibleStreamDates(range, included, "2026_05_15", "2026_05_14"), range);
  assert.deepEqual(buildVisibleStreamDates(range, included, "2026_05_15"), ["2026_05_15", "2026_05_13"]);
});

test("selectionForPageId routes stream-backed pages to their stream/date selection", () => {
  assert.deepEqual(
    selectionForPageId("stream:diary/2026_05_14", { stream: { stream_name: "diary" } }),
    { kind: "stream_single", streamName: "diary", dateName: "2026_05_14" },
  );
  assert.deepEqual(
    selectionForPageId("stream:journals/2026_05_13"),
    { kind: "stream_single", streamName: "journals", dateName: "2026_05_13" },
  );
  assert.deepEqual(
    selectionForPageId("pages:A/B"),
    { kind: "page", pageId: "pages:A/B" },
  );
  assert.equal(selectionForPageId(""), null);
});

test("primary streams display journals before diary while preserving diary semantics", () => {
  assert.deepEqual(
    orderStreamNamesForDisplay(["diary", "journals", "logs"]),
    ["journals", "diary", "logs"],
  );
  assert.deepEqual(
    orderStreamNamesForDisplay(["diary", "journals", "logs"], ["logs", "diary"]),
    ["logs", "diary", "journals"],
  );
  assert.deepEqual(
    readDualStreamNames(["diary", "journals", "logs"], ["logs", "diary", "journals"]),
    ["logs", "diary"],
  );
  assert.equal(isDiaryStream("diary"), true);
  assert.equal(isDiaryStream("journals"), false);
});

test("a sync batch invalidates only the stream pages it changed", () => {
  const diary = "stream:diary/2026_05_14";
  const journal = "stream:journals/2026_05_14";
  const first = updateStreamReloads(EMPTY_STREAM_RELOADS, {
    changedPageIds: new Set(["pages:A", diary]),
    removedPageIds: new Set(),
  });
  assert.equal(first.all, 0);
  assert.deepEqual([...first.byPage], [[diary, 1]]);

  const next = updateStreamReloads(first, {
    changedPageIds: new Set([journal]),
    removedPageIds: new Set([diary]),
  });
  assert.deepEqual([...next.byPage], [[journal, 1]]);
  assert.equal(updateStreamReloads(next, {
    changedPageIds: new Set(["pages:B"]),
    removedPageIds: new Set(),
  }), next);
  assert.deepEqual(updateStreamReloads(next, { reloaded: true }), { all: 1, byPage: new Map() });
});
