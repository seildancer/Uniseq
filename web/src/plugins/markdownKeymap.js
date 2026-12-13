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
  if (state.readOnly) return false;
  const { head } = state.selection.main;
  const line = state.doc.lineAt(head);
  const firstNonSpace = line.from + line.text.search(/\S|$/);
  const item = head <= firstNonSpace
    ? listItemAt(state, firstNonSpace, 1)
    : listItemAt(state, head);
  // An indented paragraph can parse as a continuation of the preceding list item.
  // Shift+Tab can remove its indentation without moving the surrounding list.
  const canEditLine = allowPlainText || (command === indentLess && firstNonSpace > line.from);
  if (!item || (canEditLine && item.from < line.from)) {
    return canEditLine && command(view);
  }

  // ListItem can include leading whitespace, even for a top-level item after prose.
  const marker = item.getChild("ListMark");
  const itemColumn = columnAt(state, marker.from);
  let width;
  if (command === indentMore) {
    if (item.prevSibling?.name !== "ListItem") return false;
    width = listContentColumn(state, item.prevSibling) - itemColumn;
  } else {
    const parent = item.parent?.parent;
    if (parent?.name === "ListItem") {
      width = itemColumn - columnAt(state, parent.getChild("ListMark").from);
    } else if (marker.from === firstNonSpace && itemColumn > 0) {
      width = itemColumn;
    } else {
      // Exit an empty continued list without removing a written item or its children.
      const emptyContinuation = item.prevSibling?.name === "ListItem"
        && marker.from === line.from && item.to === line.to
        && state.selection.main.empty && head === line.to && !state.sliceDoc(marker.to, head).trim();
      if (!emptyContinuation) return false;
      view.dispatch({ changes: { from: line.from, to: head }, userEvent: "input.indent" });
      return true;
    }
  }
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
