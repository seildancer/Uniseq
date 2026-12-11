import { defaultKeymap, historyKeymap, indentLess, indentMore, insertNewline, insertNewlineAndIndent } from "@codemirror/commands";
import { markdownKeymap } from "@codemirror/lang-markdown";
import { indentUnit, syntaxTree } from "@codemirror/language";
import { countColumn, Prec, StateEffect } from "@codemirror/state";
import { isSelectionInsideCode } from "../utils/autocompleteCodeGuards.js";

function listItemAt(state, position, side = -1) {
  let node = syntaxTree(state).resolveInner(position, side);
  while (node) {
    if (node.name === "ListItem") return node;
    node = node.parent;
  }
  return null;
}

function columnAt(state, position) {
  const line = state.doc.lineAt(position);
  return countColumn(line.text, state.tabSize, position - line.from);
}

function listContentColumn(state, item) {
  const marker = item.getChild("ListMark");
  const line = state.doc.lineAt(marker.to);
  const rest = line.text.slice(marker.to - line.from);
  const padding = rest.search(/[^ \t]|$/);
  const markerEnd = columnAt(state, marker.to);
  const paddingWidth = columnAt(state, marker.to + padding) - markerEnd;
  return markerEnd + (padding < rest.length && paddingWidth <= 4 ? paddingWidth : 1);
}

function changeIndent(view, command, allowPlainText = false) {
  const { state } = view;
  const { head } = state.selection.main;
  const line = state.doc.lineAt(head);
  const firstNonSpace = line.from + line.text.search(/\S|$/);
  const item = head <= firstNonSpace
    ? listItemAt(state, firstNonSpace, 1)
    : listItemAt(state, head);
  // An indented paragraph can parse as a continuation of the preceding list item.
  // Toolbar commands on continuation lines adjust the selected text directly.
  if (!item || (allowPlainText && item.from < line.from)) {
    return allowPlainText && command(view);
  }
  const nestingItem = command === indentMore ? item.prevSibling : item.parent?.parent;
  if (nestingItem?.name !== "ListItem") return false;

  const itemColumn = columnAt(state, item.from);
  const width = command === indentMore
    ? listContentColumn(state, nestingItem) - itemColumn
    : itemColumn - columnAt(state, nestingItem.from);
  if (width <= 0) return false;

  const selection = state.selection;
  const selectedItem = state.update({
    selection: { anchor: state.doc.lineAt(item.from).from, head: item.to },
    effects: StateEffect.appendConfig.of(Prec.highest(indentUnit.of(" ".repeat(width)))),
  }).state;
  return command({ state: selectedItem, dispatch: ({ changes }) => {
    view.dispatch({ changes, selection: selection.map(changes), userEvent: "input.indent" });
  } });
}

export const indentNote = (view) => changeIndent(view, indentMore, true);
export const dedentNote = (view) => changeIndent(view, indentLess, true);

export function insertNoteNewline(view) {
  const { state } = view;
  return isSelectionInsideCode(state) || listItemAt(state, state.selection.main.head)
    ? insertNewlineAndIndent(view)
    : insertNewline(view);
}

export const noteMarkdownKeymap = [
  { key: "Tab", run: (view) => changeIndent(view, indentMore),
    shift: (view) => changeIndent(view, indentLess) },
  ...markdownKeymap,
  { key: "Enter", run: insertNoteNewline, shift: insertNoteNewline },
  ...defaultKeymap, ...historyKeymap,
];
