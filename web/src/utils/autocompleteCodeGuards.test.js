import test from "node:test";
import assert from "node:assert/strict";
import { EditorState } from "@codemirror/state";
import { markdown } from "@codemirror/lang-markdown";
import { isSelectionInsideCode } from "./autocompleteCodeGuards.js";

for (const [name, doc, expected] of [
  ["inline code", "plain `#Tag`", true],
  ["fenced code", "```\n#Tag\n```", true],
  ["indented code", "    #Tag", true],
  ["normal text", "plain #Tag", false],
]) {
  test(`page autocomplete detects code in ${name}`, () => {
    const state = EditorState.create({
      doc, selection: { anchor: doc.indexOf("#Tag") + 2 }, extensions: [markdown()],
    });
    assert.equal(isSelectionInsideCode(state), expected);
  });
}
