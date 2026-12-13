import { EditorSelection } from "@codemirror/state";
import { isSelectionInsideCode } from "./autocompleteCodeGuards.js";

export function pageTriggerAtCursor(view) {
  if (!view?.hasFocus || view.state.readOnly || isSelectionInsideCode(view.state)) return null;
  const { to, empty } = view.state.selection.main;
  if (!empty) return null;
  const line = view.state.doc.lineAt(to);
  const text = view.state.sliceDoc(line.from, to);
  const bracket = text.match(/\[\[([^\]]*)$/);
  const match = bracket ?? text.match(/#([\p{L}\p{N}_/.-]*)$/u);
  if (!match) return null;
  return { kind: bracket ? "bracket" : "hash", query: match[1], from: line.from + match.index, to };
}

function matchesTrigger(view, expected) {
  const current = pageTriggerAtCursor(view);
  return current && current.from === expected.from && current.to === expected.to
    && current.kind === expected.kind && current.query === expected.query;
}

export function completePageReference(view, trigger, name) {
  if (!name || !matchesTrigger(view, trigger)) return false;
  if (view.compositionStarted) {
    // End the IME's range before replacing it or the next update can overwrite
    // the accepted tag. Android's EditContext can do this without losing focus.
    const { contentDOM } = view;
    const context = contentDOM.editContext;
    if (context) {
      contentDOM.editContext = null;
      contentDOM.editContext = context;
    } else {
      contentDOM.blur();
      view.focus();
    }
    // Committing the composition can change the query or move the caret.
    if (!matchesTrigger(view, trigger)) return false;
  }

  const insert = trigger.kind === "bracket" ? `[[${name}]]` : `#${name}`;
  view.dispatch({
    changes: { from: trigger.from, to: trigger.to, insert },
    selection: EditorSelection.cursor(trigger.from + insert.length),
    userEvent: "input.complete",
  });
  return true;
}
