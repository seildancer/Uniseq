import { syntaxTree } from "@codemirror/language";
import { Decoration, ViewPlugin, WidgetType } from "@codemirror/view";
import { convertFileSrc } from "@tauri-apps/api/core";
import { isMarkdownCodeAt } from "../utils/autocompleteCodeGuards";

const imageSizePattern = /^\{:height (\d+), :width (\d+)\}/;

const sourceMarker = Decoration.replace({});
const listMarker = Decoration.mark({ class: "markdown-list-marker" });
const headingMarkerOnly = Decoration.line({ class: "markdown-heading-marker-only" });
const codeLine = Decoration.line({ class: "markdown-code-line" });
const blockLineStyles = new Map([
  ["Blockquote", Decoration.line({ class: "markdown-quote-line" })],
  ["CodeBlock", codeLine],
  ["FencedCode", codeLine],
]);

class WhitespaceEntity extends WidgetType {
  constructor(character) {
    super();
    this.character = character;
  }

  eq(other) {
    return this.character === other.character;
  }

  toDOM() {
    const span = document.createElement("span");
    span.textContent = this.character;
    return span;
  }

  ignoreEvent() {
    return false;
  }
}

const whitespaceEntities = new Map([
  [9, Decoration.replace({ widget: new WhitespaceEntity("\t") })],
  [32, Decoration.replace({ widget: new WhitespaceEntity(" ") })],
]);

function whitespaceEntityDecoration(source) {
  const match = /^&#(?:x([\da-f]{1,6})|(\d{1,7}));$/i.exec(source);
  if (!match) return undefined;
  const [, hex, decimal] = match;
  return whitespaceEntities.get(hex ? Number.parseInt(hex, 16) : Number(decimal));
}

class HorizontalRule extends WidgetType {
  toDOM() {
    const rule = document.createElement("span");
    rule.className = "markdown-horizontal-rule";
    rule.setAttribute("role", "separator");
    return rule;
  }
}

class TaskCheckbox extends WidgetType {
  constructor(position, checked) {
    super();
    Object.assign(this, { position, checked });
  }

  eq(other) {
    return this.position === other.position && this.checked === other.checked;
  }

  toDOM(view) {
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = this.checked;
    checkbox.setAttribute("aria-label", "Toggle Markdown task");
    checkbox.addEventListener("change", async () => {
      const { doc, readOnly } = view.state;
      const checked = checkbox.checked;
      if (readOnly) {
        checkbox.checked = this.checked;
        if (!(await view.requestEditing()) || view.state.doc !== doc) return;
      }
      view.dispatch({
        changes: { from: this.position + 1, to: this.position + 2, insert: checked ? "x" : " " },
        userEvent: "input.task",
      });
    });
    return checkbox;
  }
}

class MarkdownImage extends WidgetType {
  constructor(from, to, src, alt, dimensions, readOnly) {
    super();
    Object.assign(this, { from, to, src, alt, dimensions, readOnly });
  }

  eq(other) {
    return this.from === other.from && this.to === other.to && this.src === other.src
      && this.alt === other.alt && this.dimensions === other.dimensions && this.readOnly === other.readOnly;
  }

  toDOM(view) {
    const wrapper = document.createElement("span");
    wrapper.className = "markdown-image";
    const image = document.createElement("img");
    image.src = this.src;
    image.alt = this.alt;
    image.loading = "lazy";
    const size = this.dimensions.match(imageSizePattern);
    if (size) {
      image.height = Number(size[1]);
      image.width = Number(size[2]);
    }
    wrapper.append(image);
    if (!this.readOnly) {
      const handle = document.createElement("span");
      handle.className = "markdown-image-resize";
      handle.title = "Resize image";
      handle.addEventListener("pointerdown", (event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        const { width, height } = image.getBoundingClientRect();
        if (!width || !height) return;
        const start = event.clientX;
        const pointerId = event.pointerId;
        const originalDoc = view.state.doc;
        let nextWidth = width;
        handle.setPointerCapture(pointerId);
        const move = (event) => {
          nextWidth = Math.round(Math.max(32, width + event.clientX - start));
          image.width = nextWidth;
          image.height = Math.round(nextWidth * height / width);
        };
        const finish = (event) => {
          handle.removeEventListener("pointermove", move);
          handle.removeEventListener("pointerup", finish);
          handle.removeEventListener("pointercancel", finish);
          if (event.type === "pointerup" && nextWidth !== width && view.state.doc === originalDoc && !view.state.readOnly) {
            view.dispatch({
              changes: { from: this.to, to: this.to + this.dimensions.length,
                insert: `{:height ${image.height}, :width ${image.width}}` },
              userEvent: "input.imageResize",
            });
          } else {
            image.width = Math.round(width);
            image.height = Math.round(height);
          }
        };
        handle.addEventListener("pointermove", move);
        handle.addEventListener("pointerup", finish);
        handle.addEventListener("pointercancel", finish);
      });
      wrapper.append(handle);
    }
    return wrapper;
  }

  ignoreEvent(event) {
    return event.target.closest?.(".markdown-image-resize") != null;
  }
}

function imageSource(url, workspaceRoot) {
  if (/^(?:https?:\/\/|data:image\/)/i.test(url)) return url;
  if (workspaceRoot && url.startsWith("../assets/")) {
    const relative = url.slice(3);
    if (relative.split(/[\\/]/).includes("..")) return null;
    return convertFileSrc(`${workspaceRoot.replace(/\\/g, "/").replace(/\/$/, "")}/${relative}`);
  }
  return null;
}

function buildDecorations(view, workspaceRoot) {
  const { state } = view;
  const selection = state.selection.main;
  const touches = (from, to) => view.hasFocus && selection.from <= to && selection.to >= from;
  const ranges = [];
  for (const visible of view.visibleRanges) {
    syntaxTree(state).iterate({
      from: visible.from, to: visible.to,
      enter({ name, node, from, to }) {
        const blockStyle = blockLineStyles.get(name);
        if (blockStyle) {
          const first = state.doc.lineAt(Math.max(from, visible.from)).number;
          const last = state.doc.lineAt(Math.min(to - 1, visible.to)).number;
          for (let number = first; number <= last; number += 1) {
            ranges.push(blockStyle.range(state.doc.line(number).from));
          }
        } else if (name === "ListMark" && node.parent?.parent?.name === "BulletList") {
          // Android text selection needs the marker to occupy its source position.
          ranges.push(listMarker.range(from, to));
        } else if (name === "URL" && !["Image", "Link", "LinkReference"].includes(node.parent?.name)) {
          const href = state.sliceDoc(from, to);
          if (/^https?:\/\//i.test(href)) {
            ranges.push(Decoration.mark({
              tagName: "a",
              class: "cm-url-link",
              attributes: { href, target: "_blank", rel: "noopener noreferrer" },
            }).range(from, to));
          }
        } else if (name.startsWith("ATXHeading") && /^#{1,6}[ \t]*$/.test(state.sliceDoc(from, to))) {
          ranges.push(headingMarkerOnly.range(state.doc.lineAt(from).from));
        } else if (name === "Entity" && !touches(from, to)) {
          const decoration = whitespaceEntityDecoration(state.sliceDoc(from, to));
          if (decoration) ranges.push(decoration.range(from, to));
        } else if ((name === "Escape" || name === "HardBreak")
          && !touches(from, to) && state.sliceDoc(from, from + 1) === "\\") {
          ranges.push(sourceMarker.range(from, from + 1));
        } else if (name === "HorizontalRule" && !touches(from, to)) {
          ranges.push(Decoration.replace({ widget: new HorizontalRule() }).range(from, to));
        } else if (name === "TaskMarker" && !touches(from, to)) {
          const checked = state.sliceDoc(from + 1, from + 2).toLowerCase() === "x";
          ranges.push(Decoration.replace({ widget: new TaskCheckbox(from, checked) }).range(from, to));
        } else if (name === "Image") {
          const url = node.getChild("URL");
          const src = url && imageSource(state.sliceDoc(url.from, url.to), workspaceRoot);
          const alt = state.sliceDoc(from, to).match(/^!\[([^\]]*)\]/)?.[1] ?? "";
          const dimensions = state.sliceDoc(to, state.doc.lineAt(to).to).match(imageSizePattern)?.[0] ?? "";
          if (src && !touches(from, to + dimensions.length)) {
            ranges.push(Decoration.replace({ widget: new MarkdownImage(
              from, to, src, alt, dimensions, state.readOnly,
            ) }).range(from, to + dimensions.length));
          }
        }
      },
    });

    const text = state.sliceDoc(visible.from, visible.to);
    for (const match of text.matchAll(/(?:^|(?<=\s))#([\p{L}\p{N}_/.-]+)/gu)) {
      const from = visible.from + match.index;
      if (!isMarkdownCodeAt(state, from + 1)) {
        ranges.push(Decoration.mark({ class: "tag-link tag-link-hash", attributes: { "data-page": match[1] } })
          .range(from, from + match[0].length));
      }
    }
  }
  return Decoration.set(ranges, true);
}

export function markdownExtras(workspaceRoot, openPage) {
  return ViewPlugin.fromClass(class {
    constructor(view) {
      this.decorations = buildDecorations(view, workspaceRoot);
    }

    update(update) {
      if (update.docChanged || update.selectionSet || update.viewportChanged || update.focusChanged
        || update.startState.readOnly !== update.state.readOnly
        || syntaxTree(update.startState) !== syntaxTree(update.state)) {
        this.decorations = buildDecorations(update.view, workspaceRoot);
      }
    }
  }, {
    decorations: (plugin) => plugin.decorations,
    eventObservers: {
      touchstart(event, view) {
        // Focus before Android begins its native long-press selection.
        if (!view.hasFocus && event.target.closest?.("a.cm-url-link")) {
          view.contentDOM.focus({ preventScroll: true });
        }
      },
    },
    eventHandlers: {
      click(event) {
        const tag = event.target.closest?.(".tag-link-hash");
        if (!tag) return false;
        openPage(tag.dataset.page);
        return true;
      },
    },
  });
}
