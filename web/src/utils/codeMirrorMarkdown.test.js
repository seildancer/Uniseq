import test from "node:test";
import assert from "node:assert/strict";
import { history, undo } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { EditorState } from "@codemirror/state";
import { dedentNote, indentNote, noteMarkdownKeymap } from "../plugins/markdownKeymap.js";
import { activeMarkdownBlock, thoughtCardLines, toEditorBlockSpans } from "../plugins/markdownBlockHighlight.js";
import { preserveMarkdownLineEndings, readMarkdown, replaceExternalMarkdown } from "./codeMirrorMarkdown.js";
import { completePageReference, pageTriggerAtCursor } from "./pageAutocomplete.js";

test("an empty editor has one writable card without inserting text", () => {
  const { doc } = EditorState.create();
  const cards = thoughtCardLines(doc, []);
  assert.equal(cards.size, 1);
  assert.equal(cards.iter().value.spec.class, "thought-card thought-start thought-end thought-empty");
  assert.equal(doc.length, 0);
});

test("the last card includes trailing blank lines without changing the note", () => {
  for (const suffix of ["\n", "\n\n", "\n  \n"]) {
    const { doc } = EditorState.create({ doc: "note" + suffix });
    const cards = thoughtCardLines(doc, [{ from: 0, to: 5 }]);
    const ends = [];
    cards.between(0, doc.length, (from, _, line) => {
      if (line.spec.class.includes("thought-end")) ends.push(from);
    });
    assert.deepEqual(ends, [doc.line(doc.lines).from]);
    assert.equal(doc.toString(), "note" + suffix);
  }
});

test("only blank lines between cards are compact separators", () => {
  const { doc } = EditorState.create({ doc: "a\n\n\nb\ntext\nc" });
  const cards = thoughtCardLines(doc, [{ from: 0, to: 1 }, { from: 4, to: 5 }, { from: 11, to: 12 }]);
  const separators = [];
  cards.between(0, doc.length, (from, _, line) => {
    if (line.spec.class === "thought-separator") separators.push(from);
  });
  assert.deepEqual(separators, [2, 3]);
});

test("three Enters give the empty draft the same card and gap as a written note", () => {
  for (const next of ["", "다음 기록"]) {
    const source = "첫 줄🌱\n\n\n" + next;
    const { doc } = EditorState.create({ doc: source });
    const cards = thoughtCardLines(doc, [
      { from: 0, to: doc.line(1).to },
      { from: doc.line(4).from, to: doc.length },
    ]);
    const lines = [];
    cards.between(0, doc.length, (from, _, line) => lines.push([from, line.spec.class, line.spec.attributes?.style]));
    assert.deepEqual(lines, [
      [0, "thought-card thought-start thought-end", undefined],
      [doc.line(2).from, "thought-separator", "--separator-height: 2.5px"],
      [doc.line(3).from, "thought-separator", "--separator-height: 2.5px"],
      [doc.line(4).from, "thought-card thought-start thought-end", undefined],
    ]);
    assert.equal(doc.toString(), source);
  }
});

test("sibling and nested bullets share one card before a prose card", () => {
  const { doc } = EditorState.create({ doc: "- a\n  - b\n- c\ntext\n\nmore" });
  const spans = [
    { from: 0, to: 10 }, { from: 4, to: 10 }, { from: 10, to: 14 },
    { from: 14, to: doc.length },
  ];
  const cards = thoughtCardLines(doc, spans);
  const classes = [];
  cards.between(0, doc.length, (_, __, line) => classes.push(line.spec.class));
  assert.deepEqual(classes, [
    "thought-card thought-start", "thought-card", "thought-card thought-end",
    "thought-card thought-start thought-gap", "thought-card", "thought-card thought-end",
  ]);
  assert.equal(activeMarkdownBlock(spans, 8, doc.length), spans[1]);
  assert.equal(activeMarkdownBlock(spans, 12, doc.length), spans[2]);
});

test("prose and its three-Enter splits separate bullet runs, including an empty new item", () => {
  const { doc } = EditorState.create({ doc: "앞\n- 하나\n- 둘\n중간\n\n\n다음\n\t- 셋\n\n- " });
  const cards = thoughtCardLines(doc, [1, 2, 3, 4, 7, 8, 10].map(n => ({
    from: doc.line(n).from, to: doc.line(n).to,
  })));
  const classes = [];
  cards.between(0, doc.length, (_, __, line) => classes.push(line.spec.class));
  assert.deepEqual(classes, [
    "thought-card thought-start thought-end",
    "thought-card thought-start thought-gap", "thought-card thought-end",
    "thought-card thought-start thought-end thought-gap",
    "thought-separator", "thought-separator",
    "thought-card thought-start thought-end",
    "thought-card thought-start thought-gap", "thought-card", "thought-card thought-end",
  ]);
});

test("a thematic break between bullets remains a separate plaintext card", () => {
  const { doc } = EditorState.create({ doc: "- first\n- - -\n- second\n-" });
  const cards = thoughtCardLines(doc, [1, 2, 3, 4].map(n => ({
    from: doc.line(n).from, to: doc.line(n).to,
  })));
  const starts = [];
  cards.between(0, doc.length, (from, _, line) => {
    if (line.spec.class.includes("thought-start")) starts.push(doc.lineAt(from).number);
  });
  assert.deepEqual(starts, [1, 2, 3]);
});

function editor(doc) {
  const view = {
    state: EditorState.create({
      doc,
      extensions: [markdown({ base: markdownLanguage, addKeymap: false }), history(), preserveMarkdownLineEndings(doc)],
    }),
    dispatch(transaction) {
      view.state = transaction.startState ? transaction.state : view.state.update(transaction).state;
    },
  };
  return view;
}

function pressEnter(view) {
  return noteMarkdownKeymap.some(({ key, run }) => key === "Enter" && run?.(view));
}

test("three plain Enter key commands leave exactly three source line endings", () => {
  const view = editor("A");
  view.dispatch({ selection: { anchor: 1 } });
  for (let index = 0; index < 3; index += 1) {
    assert.ok(pressEnter(view));
  }
  view.dispatch({ changes: { from: view.state.doc.length, insert: "B" } });
  assert.equal(readMarkdown(view.state), "A\n\n\nB");
});

test("indent and dedent move the entire bullet subtree", () => {
  const source = "- A\n- Parent\n  - Child\n- Next";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.indexOf("Parent") + 2 } });
  const tab = noteMarkdownKeymap.find(({ key }) => key === "Tab");
  assert.equal(tab.run(view), true);
  assert.equal(readMarkdown(view.state), "- A\n  - Parent\n    - Child\n- Next");
  assert.equal(tab.shift(view), true);
  assert.equal(readMarkdown(view.state), source);
});

test("Shift+Tab and the toolbar outdent a new bullet after an indented list in prose", () => {
  const tab = noteMarkdownKeymap.find(({ key }) => key === "Tab");
  for (const dedent of [tab.shift, dedentNote]) {
    const source = "일반 문장\n  - 첫 항목";
    const view = editor(source);
    view.dispatch({ selection: { anchor: source.length } });
    assert.ok(pressEnter(view));
    assert.equal(readMarkdown(view.state), source + "\n  - ");
    assert.equal(dedent(view), true);
    assert.equal(readMarkdown(view.state), source + "\n- ");
    assert.equal(view.state.selection.main.head, view.state.doc.length);
    assert.equal(undo(view), true);
    assert.equal(readMarkdown(view.state), source + "\n  - ");
  }
});

test("outdenting a newly continued empty top-level bullet returns to prose", () => {
  const source = "Text\n- Item";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.length } });
  assert.ok(pressEnter(view));
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), source + "\n");
  assert.equal(undo(view), true);
  assert.equal(readMarkdown(view.state), source + "\n- ");
});

test("outdent preserves a written root item and an empty parent with children", () => {
  for (const [before, after] of [["- First\n- Written", ""], ["- First\n- ", "\n  - Child"]]) {
    const view = editor(before + after);
    view.dispatch({ selection: { anchor: before.length } });
    assert.equal(dedentNote(view), false);
    assert.equal(readMarkdown(view.state), before + after);
  }
});

test("Shift+Tab removes indentation on a continuation without moving its list", () => {
  const source = "- Parent\n  - Child\n    Paragraph";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.length } });
  const tab = noteMarkdownKeymap.find(({ key }) => key === "Tab");
  assert.equal(tab.shift(view), true);
  assert.equal(readMarkdown(view.state), "- Parent\n  - Child\n  Paragraph");
});

test("outdent aligns actual markers and keeps the subtree, siblings and following prose intact", () => {
  const source = "Text\n  - First\n  - Second\n    - Child\n  - Third\n\nAfter";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.indexOf("Second") } });
  assert.equal(indentNote(view), true);
  assert.equal(readMarkdown(view.state), "Text\n  - First\n    - Second\n      - Child\n  - Third\n\nAfter");
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), source);
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), "Text\n  - First\n- Second\n  - Child\n  - Third\n\nAfter");
});

test("toolbar indentation adjusts ordinary text while Tab remains available for focus navigation", () => {
  const view = editor("First\nSecond");
  view.dispatch({ selection: { anchor: 2, head: 10 } });

  const tab = noteMarkdownKeymap.find(({ key }) => key === "Tab");
  assert.equal(tab.run(view), false);
  assert.equal(indentNote(view), true);
  assert.equal(readMarkdown(view.state), "  First\n  Second");
  assert.deepEqual([view.state.selection.main.anchor, view.state.selection.main.head], [4, 14]);
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), "First\nSecond");
});

test("the toolbar can outdent an indented paragraph that follows a list", () => {
  const source = "- List item\n\nParagraph";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.length } });
  assert.equal(indentNote(view), true);
  assert.equal(readMarkdown(view.state), "- List item\n\n  Paragraph");
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), source);
});

test("toolbar indentation at a bullet marker preserves list rules and moves its subtree", () => {
  const source = "- First\n- Parent\n  - Child";
  const view = editor(source);
  assert.equal(indentNote(view), false);
  assert.equal(dedentNote(view), false);
  view.dispatch({ selection: { anchor: source.indexOf("- Parent") } });
  assert.equal(indentNote(view), true);
  assert.equal(readMarkdown(view.state), "- First\n  - Parent\n    - Child");
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), source);
});

test("toolbar indentation aligns numbered items and their children with the parent content", () => {
  const source = "10. First\n11. Parent\n    - Child";
  const view = editor(source);
  view.dispatch({ selection: { anchor: source.indexOf("11.") } });
  assert.equal(indentNote(view), true);
  assert.equal(readMarkdown(view.state), "10. First\n    11. Parent\n        - Child");
  assert.equal(dedentNote(view), true);
  assert.equal(readMarkdown(view.state), source);
});

test("a tap accepts a tag during Android composition and keeps the surrounding note intact", () => {
  const prefix = "첫 줄\n여행 #서";
  const view = editor(prefix + " 일정\n\n\n다음 기록");
  view.dispatch({ selection: { anchor: prefix.length } });
  view.hasFocus = true;
  view.compositionStarted = true;
  const context = {};
  let attached = context;
  view.contentDOM = {
    get editContext() { return attached; },
    set editContext(value) {
      attached = value;
      if (!value) view.compositionStarted = false;
    },
  };
  const trigger = pageTriggerAtCursor(view);
  assert.equal(completePageReference(view, trigger, "서울여행"), true);
  assert.equal(view.compositionStarted, false);
  assert.equal(attached, context);
  assert.equal(readMarkdown(view.state), "첫 줄\n여행 #서울여행 일정\n\n\n다음 기록");
  assert.equal(view.state.selection.main.head, "첫 줄\n여행 #서울여행".length);
  assert.equal(undo(view), true);
  assert.equal(readMarkdown(view.state), prefix + " 일정\n\n\n다음 기록");
});

test("a wiki link can be accepted while native contenteditable is composing", () => {
  const view = editor("See [[여");
  view.dispatch({ selection: { anchor: view.state.doc.length } });
  view.hasFocus = true;
  view.compositionStarted = true;
  view.contentDOM = { blur() { view.hasFocus = false; view.compositionStarted = false; } };
  view.focus = () => { view.hasFocus = true; };
  assert.equal(completePageReference(view, pageTriggerAtCursor(view), "여행/준비"), true);
  assert.equal(view.hasFocus, true);
  assert.equal(view.compositionStarted, false);
  assert.equal(readMarkdown(view.state), "See [[여행/준비]]");
});

test("a stale completion cannot replace a different trigger or a changed IME query", () => {
  const view = editor("#서 #서");
  view.hasFocus = true;
  view.dispatch({ selection: { anchor: 2 } });
  const trigger = pageTriggerAtCursor(view);
  view.dispatch({ selection: { anchor: 5 } });
  assert.equal(completePageReference(view, trigger, "서울"), false);
  view.dispatch({ selection: { anchor: 2 } });
  view.compositionStarted = true;
  view.contentDOM = { blur() { view.dispatch({ changes: { from: 1, to: 2, insert: "선" } }); } };
  view.focus = () => {};
  assert.equal(completePageReference(view, trigger, "서울"), false);
  assert.equal(readMarkdown(view.state), "#선 #서");
});

test("editing text preserves existing CRLF and mixed line endings", () => {
  const source = "한국어\r\n\r\n\r\n다음\n\n문단\r끝";
  const view = editor(source);
  assert.equal(readMarkdown(view.state), source);
  view.dispatch({ changes: { from: 0, to: 3, insert: "첫 문장" } });
  assert.equal(readMarkdown(view.state), source.replace("한국어", "첫 문장"));
  view.dispatch({ changes: { from: 4, to: 6 } });
  assert.equal(readMarkdown(view.state), "첫 문장\r\n다음\n\n문단\r끝");
  assert.equal(undo(view), true);
  assert.equal(readMarkdown(view.state), source);
});

test("replacing selected Markdown with clipboard source leaves legacy syntax untouched", () => {
  const source = [
    String.raw`\# Literal heading`,
    String.raw`\- Literal list item`,
    "&#x20; &#x9; #Page",
    "A hard break\\",
    "second line",
    "",
    "- An actual list item",
    "",
  ].join("\n");
  const view = editor(source);
  view.dispatch({ selection: { anchor: 0, head: view.state.doc.length } });
  const { from, to } = view.state.selection.main;
  const clipboardSource = view.state.sliceDoc(from, to);
  view.dispatch({ changes: { from, to, insert: clipboardSource }, userEvent: "input.paste" });
  assert.equal(readMarkdown(view.state), source);
});

test("external reload retains source line endings and the next input uses that convention", () => {
  const view = editor("old\n");
  replaceExternalMarkdown(view, "A\r\n\r\n\r\nB");
  assert.equal(readMarkdown(view.state), "A\r\n\r\n\r\nB");
  view.dispatch({ changes: { from: view.state.doc.length, insert: "\nC" } });
  assert.equal(readMarkdown(view.state), "A\r\n\r\n\r\nB\r\nC");
});

test("external reload maps the cursor through edits and does not move it for line-ending changes", () => {
  const view = editor("A\n\n\n둘째 기록🌱");
  const position = view.state.doc.toString().indexOf("기록");
  view.dispatch({ selection: { anchor: position } });
  replaceExternalMarkdown(view, "A\r\n\r\n\r\n둘째 기록🌱");
  assert.equal(view.state.selection.main.head, position);
  replaceExternalMarkdown(view, "앞 문단\r\n\r\n\r\n둘째 기록🌱");
  assert.equal(view.state.selection.main.head, view.state.doc.toString().indexOf("기록"));
});

test("Rust byte ranges map to Unicode edit positions and select the nearest bullet", () => {
  const text = "첫 글🌱\n\n\n- 평문\n  - 자식";
  const parent = text.indexOf("-");
  const child = text.lastIndexOf("-");
  const byte = (index) => Buffer.byteLength(text.slice(0, index));
  const spans = toEditorBlockSpans(text, [
    { start: 0, end: byte(parent - 3) },
    { start: byte(parent), end: byte(text.length) },
    { start: byte(child - 2), end: byte(text.length) },
  ]);
  assert.equal(activeMarkdownBlock(spans, parent - 1, text.length), undefined);
  assert.deepEqual(activeMarkdownBlock(spans, parent - 3, text.length, true), { from: 0, to: parent - 3 });
  assert.deepEqual(activeMarkdownBlock(spans, parent + 2, text.length), { from: parent, to: text.length });
  assert.deepEqual(activeMarkdownBlock(spans, child + 2, text.length), { from: child - 2, to: text.length });
});
