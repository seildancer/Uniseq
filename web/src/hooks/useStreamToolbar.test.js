import assert from "node:assert/strict";
import test from "node:test";
import { nextToolbarState, streamTitleFit } from "./useStreamToolbar.js";

const desktop = {
  available: 555,
  offset: 0,
  isMobile: false,
  padWidth: 87,
  labelEnds: [70, 483],
  hasTabs: false,
};

test("desktop headings need room at both card edges, independently of Scratchpad", () => {
  assert.deepEqual(streamTitleFit(desktop), { pad: true, labels: true });
  assert.deepEqual(streamTitleFit({ ...desktop, available: 485 }), { pad: true, labels: false });
  assert.deepEqual(streamTitleFit({ ...desktop, offset: 82 }), { pad: false, labels: false });
});

test("a split editor keeps its full-width tabs even with room for a short title", () => {
  const split = { ...desktop, available: 444, labelEnds: [70, 297], hasTabs: true };
  assert.deepEqual(streamTitleFit(split), { pad: true, labels: false });
});

test("mobile reserves the side controls, including navigation history", () => {
  const phone = { ...desktop, available: 182, offset: 90, isMobile: true, hasTabs: true };
  assert.deepEqual(streamTitleFit(phone), { pad: true, labels: false });
  assert.deepEqual(streamTitleFit({ ...phone, available: 92 }), { pad: false, labels: false });
  const single = { ...phone, hasTabs: false, labelEnds: [70] };
  assert.deepEqual(streamTitleFit(single), { pad: true, labels: true });
  assert.deepEqual(streamTitleFit({ ...single, available: 92 }), { pad: false, labels: true });
  assert.deepEqual(streamTitleFit({ ...single, available: 64 }), { pad: false, labels: false });
});

test("tools hide after the tabs reach the top and reappear on an upward scroll", () => {
  let tools = { hidden: false, anchor: 0 };
  function scroll(top) {
    tools = nextToolbarState(tools, top, 176);
    return tools.hidden;
  }
  assert.equal(scroll(140), false);
  assert.equal(scroll(190), true);
  assert.equal(scroll(450), true);
  assert.equal(scroll(448), true);
  assert.equal(scroll(445), true);
  assert.equal(scroll(441), false);
  assert.equal(scroll(446), false);
  assert.equal(scroll(452), true);
  assert.equal(scroll(0), false);
});

test("a taller Scratchpad restores the toolbar before the tabs reach it again", () => {
  const hidden = { hidden: true, anchor: 185 };
  assert.deepEqual(nextToolbarState(hidden, 185, 225), { hidden: false, anchor: 185 });
});
