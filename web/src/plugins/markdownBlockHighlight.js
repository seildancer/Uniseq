import { StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";

const setBlockSpans = StateEffect.define();
const spansField = StateField.define({
  create: () => [],
  update(spans, transaction) {
    const update = transaction.effects.find((effect) => effect.is(setBlockSpans));
    if (update) return update.value;
    if (!transaction.docChanged) return spans;
    return spans.map(({ from, to }) => ({
      from: transaction.changes.mapPos(from, -1),
      to: transaction.changes.mapPos(to, 1),
    }));
  },
});

export function toEditorBlockSpans(text, spans) {
  const positions = new Map();
  let bytes = 0;
  let units = 0;
  for (const char of text) {
    positions.set(bytes, units);
    const code = char.codePointAt(0);
    bytes += code <= 0x7f ? 1 : code <= 0x7ff ? 2 : code <= 0xffff ? 3 : 4;
    units += char.length;
  }
  positions.set(bytes, units);
  return spans.map(({ start, end }) => ({ from: positions.get(start), to: positions.get(end) }));
}

export function activeMarkdownBlock(spans, position, length, atLineEnd = false) {
  // The backend sends parents before their children in source order.
  return spans.findLast(({ from, to }) => from <= position
    && (position < to || (position === to && (position === length || atLineEnd))));
}

const activeLine = Decoration.line({ class: "markdown-block-active" });
const blockDecorations = EditorView.decorations.compute([spansField, "selection"], (state) => {
  const position = state.selection.main.head;
  const line = state.doc.lineAt(position);
  const span = activeMarkdownBlock(state.field(spansField), position, state.doc.length,
    position === line.to && line.from < position);
  if (!span) return Decoration.none;
  const first = state.doc.lineAt(span.from).number;
  const last = position === span.to && position === line.from
    ? line.number
    : state.doc.lineAt(Math.max(span.from, span.to - 1)).number;
  const lines = [];
  for (let number = first; number <= last; number += 1) {
    lines.push(activeLine.range(state.doc.line(number).from));
  }
  return Decoration.set(lines);
});

const readBlockSpans = ViewPlugin.fromClass(class {
  constructor(view) {
    this.refresh(view);
  }

  update(update) {
    if (update.docChanged || update.focusChanged) this.refresh(update.view);
  }

  async refresh(view) {
    const doc = view.state.doc;
    if (this.pending || !view.hasFocus || this.requestedDoc === doc) return;
    this.pending = true;
    this.requestedDoc = doc;
    try {
      const text = doc.toString();
      const spans = await invoke("markdown_block_spans", { text });
      if (!this.destroyed && view.state.doc === doc) {
        view.dispatch({ effects: setBlockSpans.of(toEditorBlockSpans(text, spans)) });
      }
    } catch (error) {
      this.requestedDoc = null;
      console.error("Failed to read Markdown block spans", error);
    } finally {
      this.pending = false;
      if (!this.destroyed && view.state.doc !== doc) void this.refresh(view);
    }
  }

  destroy() {
    this.destroyed = true;
  }
});

export const markdownBlockHighlight = [spansField, blockDecorations, readBlockSpans];
