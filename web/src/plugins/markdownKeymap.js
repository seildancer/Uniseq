import { defaultKeymap, historyKeymap, indentLess, indentMore, insertNewline, insertNewlineAndIndent } from "@codemirror/commands";
import { markdownKeymap } from "@codemirror/lang-markdown";
import { syntaxTree } from "@codemirror/language";
import { isSelectionInsideCode } from "../utils/autocompleteCodeGuards.js";

function listItemAtSelection(state) {
  let node = syntaxTree(state).resolveInner(state.selection.main.head, -1);
  while (node) {
    if (node.name === "ListItem") return node;
    node = node.parent;
  }
  return null;
}

function changeListIndent(view, command) {
  const { state } = view;
  const item = listItemAtSelection(state);
  if (!item) return false;
  if (command === indentMore && item.prevSibling?.name !== "ListItem") return false;
  if (command === indentLess && item.parent?.parent?.name !== "ListItem") return false;

  const selection = state.selection;
  const itemSelection = { anchor: state.doc.lineAt(item.from).from, head: item.to };
  const selectedItem = state.update({ selection: itemSelection }).state;
  return command({ state: selectedItem, dispatch: ({ changes }) => {
    view.dispatch({ changes, selection: selection.map(changes), userEvent: "input.indent" });
  } });
}

function enterWithinBlock(view) {
  return isSelectionInsideCode(view.state) || listItemAtSelection(view.state)
    ? insertNewlineAndIndent(view)
    : insertNewline(view);
}

export const noteMarkdownKeymap = [
  { key: "Tab", run: (view) => changeListIndent(view, indentMore),
    shift: (view) => changeListIndent(view, indentLess) },
  ...markdownKeymap,
  { key: "Enter", run: enterWithinBlock, shift: enterWithinBlock },
  ...defaultKeymap, ...historyKeymap,
];
