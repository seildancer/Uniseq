import assert from "node:assert/strict";
import test from "node:test";
import { observeMobileKeyboard } from "./useMobileKeyboard.js";

test("hiding the mobile keyboard keeps the editor focused and selection intact", async (t) => {
  const visualViewport = Object.assign(new EventTarget(), { height: 500, offsetTop: 0 });
  const window = Object.assign(new EventTarget(), { innerHeight: 800, visualViewport });
  const editor = {
    isContentEditable: true,
    selection: "selected text",
    blur() {
      document.activeElement = null;
      this.selection = "";
    },
  };
  const document = Object.assign(new EventTarget(), { activeElement: editor });

  const browserGlobals = {
    window,
    document,
    requestAnimationFrame: (callback) => setTimeout(callback, 0),
    cancelAnimationFrame: clearTimeout,
  };
  const originalGlobals = Object.getOwnPropertyDescriptors(globalThis);
  for (const [key, value] of Object.entries(browserGlobals)) {
    Object.defineProperty(globalThis, key, { value, configurable: true });
  }
  let stopWatching;
  t.after(() => {
    stopWatching?.();
    for (const key of Object.keys(browserGlobals)) {
      if (originalGlobals[key]) Object.defineProperty(globalThis, key, originalGlobals[key]);
      else delete globalThis[key];
    }
  });

  let nextUpdate;
  function waitForUpdate() {
    return new Promise((resolve) => { nextUpdate = resolve; });
  }

  const initial = waitForUpdate();
  stopWatching = observeMobileKeyboard((state) => nextUpdate(state));
  assert.deepEqual(await initial, {
    keyboardHeight: 300,
    visibleViewportHeight: 500,
    isKeyboardVisible: true,
  });

  const dismissed = waitForUpdate();
  visualViewport.height = 800;
  visualViewport.dispatchEvent(new Event("resize"));
  assert.deepEqual(await dismissed, {
    keyboardHeight: 0,
    visibleViewportHeight: 800,
    isKeyboardVisible: false,
  });
  assert.equal(document.activeElement, editor);
  assert.equal(editor.selection, "selected text");

  const reopened = waitForUpdate();
  visualViewport.height = 500;
  visualViewport.dispatchEvent(new Event("resize"));
  assert.equal((await reopened).isKeyboardVisible, true);
});
