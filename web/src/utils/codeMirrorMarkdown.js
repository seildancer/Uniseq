import { invertedEffects } from "@codemirror/commands";
import { Annotation, MapMode, StateEffect, StateField, Transaction } from "@codemirror/state";

export const externalMarkdownChange = Annotation.define();
const restoreLineEndings = StateEffect.define();

function readLineEndings(source) {
  const endings = new Map();
  let removed = 0;
  let preferred = null;
  for (const match of source.matchAll(/\r\n|\r|\n/g)) {
    const [ending] = match;
    preferred ??= ending;
    if (ending !== "\n") endings.set(match.index - removed, ending);
    removed += ending.length - 1;
  }
  return { endings, preferred: preferred ?? "\n" };
}

const lineEndings = StateField.define({
  create: () => readLineEndings(""),
  update(value, transaction) {
    const restored = transaction.effects.findLast((effect) => effect.is(restoreLineEndings));
    if (restored) return restored.value;
    if (!transaction.docChanged) return value;

    const { preferred } = value;
    const endings = new Map();
    for (const [position, ending] of value.endings) {
      const mapped = transaction.changes.mapPos(position, 1, MapMode.TrackAfter);
      if (mapped != null) endings.set(mapped, ending);
    }
    if (preferred !== "\n") {
      transaction.changes.iterChanges((_from, _to, start, _end, inserted) => {
        for (let number = 1; number < inserted.lines; number += 1) {
          endings.set(start + inserted.line(number).to, preferred);
        }
      });
    }
    return { endings, preferred };
  },
});

export function preserveMarkdownLineEndings(source) {
  return [
    lineEndings.init(() => readLineEndings(source)),
    invertedEffects.of((transaction) => transaction.docChanged
      ? [restoreLineEndings.of(transaction.startState.field(lineEndings))]
      : []),
  ];
}

export function readMarkdown(state) {
  const source = state.doc.toString();
  const { endings } = state.field(lineEndings);
  return endings.size ? source.replace(/\n/g, (_, index) => endings.get(index) ?? "\n") : source;
}

export function replaceExternalMarkdown(view, source) {
  const state = view.state;
  const current = state.doc.toString();
  const next = state.toText(source).toString();
  let from = 0;
  let to = current.length;
  let nextEnd = next.length;
  while (from < to && from < nextEnd && current[from] === next[from]) from += 1;
  while (from < to && from < nextEnd && current[to - 1] === next[nextEnd - 1]) {
    to -= 1;
    nextEnd -= 1;
  }

  view.dispatch({
    changes: from === to && from === nextEnd ? undefined : { from, to, insert: next.slice(from, nextEnd) },
    effects: restoreLineEndings.of(readLineEndings(source)),
    annotations: [externalMarkdownChange.of(true), Transaction.addToHistory.of(false)],
  });
}
