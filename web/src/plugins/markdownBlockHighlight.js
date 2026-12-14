import { Facet, StateEffect, StateField } from "@codemirror/state";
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

const cardsEnabled = Facet.define({ combine: values => values.includes(true) });

function isBullet(text) {
  // Match the outliner marker in core/parser.rs, excluding thematic breaks.
  return /^[ \t]*-(?:[ \t]|$)/.test(text) && !/^[ \t]*-(?:[ \t]*-){2,}[ \t]*$/.test(text);
}

function thoughtCardRanges(doc, spans) {
  const cards = [];
  let end = -1;
  for (const { from, to } of spans) {
    // Parent spans precede and contain all their descendants.
    // The parser also emits an empty draft at EOF after the third Enter.
    const isDraft = from === to && to === doc.length;
    if (from < end || (to <= from && !isDraft)) continue;
    end = to;
    const line = doc.lineAt(from);
    const previous = cards.at(-1);
    if (previous && line.number <= previous.last) continue;
    const last = isDraft ? line.number : doc.lineAt(to - 1).number;
    const bullet = isBullet(line.text);
    // Only merge the visual ranges. Each item keeps its own editable span.
    if (bullet && previous?.bullet) {
      previous.last = last;
    } else {
      cards.push({ first: line.number, last, bullet });
    }
  }
  // CodeMirror lays out a line after a final newline. Keep trailing blank
  // lines inside the last card so its edge aligns with the opposite pane.
  const final = cards.at(-1);
  if (final && final.last < doc.lines && !doc.sliceString(doc.line(final.last).to).trim()) {
    final.last = doc.lines;
  }
  return cards;
}

export function thoughtCardLines(doc, spans) {
  if (!doc.length) {
    return Decoration.set([Decoration.line({ class: "thought-card thought-start thought-end thought-empty" }).range(0)]);
  }
  const lines = [];
  let previous = 0;
  for (const { first, last } of thoughtCardRanges(doc, spans)) {
    if (previous && first > previous + 1 && !doc.sliceString(doc.line(previous).to, doc.line(first).from).trim()) {
      const separator = Decoration.line({
        class: "thought-separator",
        attributes: { style: `--separator-height: ${5 / (first - previous - 1)}px` },
      });
      for (let n = previous + 1; n < first; n++) {
        lines.push(separator.range(doc.line(n).from));
      }
    }
    for (let n = first; n <= last; n++) {
      let cls = "thought-card";
      if (n === first) cls += " thought-start";
      if (n === last) cls += " thought-end";
      if (n === first && previous && previous + 1 === first) cls += " thought-gap";
      lines.push(Decoration.line({ class: cls }).range(doc.line(n).from));
    }
    previous = last;
  }
  return Decoration.set(lines);
}

export const thoughtCards = [
  cardsEnabled.of(true),
  EditorView.decorations.compute([spansField, "doc"], state =>
    thoughtCardLines(state.doc, state.field(spansField))),
];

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
    if (this.pending || this.requestedDoc === doc) return;
    if (!view.hasFocus && !view.state.facet(cardsEnabled)) return;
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
