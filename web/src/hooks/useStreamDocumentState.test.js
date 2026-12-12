import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement, useReducer } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useStreamDocumentState } from "./useStreamDocumentState.js";

test("undo during a stream save cannot pair old text with the in-flight revision", () => {
  const original = { text: "A", revision: 1 };
  const pending = { text: "AB", revision: 2 };
  const undone = { text: "A", revision: 3 };
  const saves = [
    [original, { applyText: true }],
    [pending, { applyText: false }],
    [undone, { applyText: true }],
  ];
  const snapshots = [];
  function Stream() {
    const [step, advance] = useReducer((n) => n + 1, 0);
    const { backedText, backedRevision, handlePersisted } = useStreamDocumentState({
      streamName: "work", dateName: "2026_11_14", existingPageId: "stream:work/2026_11_14",
    });
    if (step) snapshots.push({ text: backedText, revision: backedRevision });
    if (step < saves.length) {
      handlePersisted(...saves[step]);
      advance();
    }
    return null;
  }

  // Exercise state transitions without mounting effects that load data via Tauri.
  renderToStaticMarkup(createElement(Stream));
  assert.deepEqual(snapshots, [original, original, undone]);
});
