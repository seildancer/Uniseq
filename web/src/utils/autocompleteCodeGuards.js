import { syntaxTree } from "@codemirror/language";

export function isMarkdownCodeAt(state, position) {
  let node = syntaxTree(state).resolveInner(position, -1);
  while (node) {
    if (["FencedCode", "CodeBlock", "InlineCode"].includes(node.name)) return true;
    node = node.parent;
  }
  return false;
}

export function isSelectionInsideCode(state) {
  return isMarkdownCodeAt(state, state.selection.main.head);
}
