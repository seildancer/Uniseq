import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { EditorSelection } from "@codemirror/state";
import { invoke } from "@tauri-apps/api/core";
import pageLeafName from "../utils/pageLeafName";
import { pageRefBody, pageRefLabel } from "../utils/pageRefs.js";
import { isSelectionInsideCode } from "../utils/autocompleteCodeGuards.js";

function detectTagTrigger(text) {
  const bracketMatch = text.match(/\[\[([^\]]*)$/);
  if (bracketMatch) {
    return { kind: "bracket", query: bracketMatch[1], triggerStart: bracketMatch.index };
  }
  const hashMatch = text.match(/#([\p{L}\p{N}_/.-]*)$/u);
  if (hashMatch) {
    return { kind: "hash", query: hashMatch[1], triggerStart: hashMatch.index };
  }
  return null;
}

export default function AutocompleteEditor({
  get,
  refreshAutocompleteRef,
  pages,
  children,
  className = "markdown-editor",
  onFocusChange = null,
}) {
  const [autocomplete, setAutocomplete] = useState(null);
  const activeItemRef = useRef(null);
  const checkFrameRef = useRef(null);
  const rootRef = useRef(null);
  const dropdownRef = useRef(null);

  function clearAutocomplete() {
    cancelAnimationFrame(checkFrameRef.current);
    checkFrameRef.current = null;
    setAutocomplete(null);
  }

  function getBlockInfo() {
    const view = get();
    if (!view || !view.hasFocus || view.state.readOnly) return null;
    if (isSelectionInsideCode(view.state)) return null;
    const { from, empty } = view.state.selection.main;
    if (!empty) return null;
    const blockStart = view.state.doc.lineAt(from).from;
    const textBefore = view.state.sliceDoc(blockStart, from);
    return { view, from, blockStart, textBefore };
  }

  function checkAutocomplete() {
    const info = getBlockInfo();
    if (!info) { setAutocomplete(null); return; }
    const { view, from, blockStart, textBefore } = info;
    const trigger = detectTagTrigger(textBefore);
    if (!trigger) { setAutocomplete(null); return; }
    const q = trigger.query.toLowerCase();
    const suggestions = pages
      .filter((p) => {
        const refBody = pageRefBody(p.page_id).toLowerCase();
        const title = (p.title || "").toLowerCase();
        const leaf = pageLeafName(p.page_id).toLowerCase();
        return refBody.includes(q) || title.includes(q) || leaf.includes(q);
      })
      .slice(0, 8);
    const createName = suggestions.length === 0 && trigger.query.length > 0 ? trigger.query : null;
    if (!suggestions.length && !createName) { setAutocomplete(null); return; }
    const coords = view.coordsAtPos(from);
    if (!coords) { setAutocomplete(null); return; }
    setAutocomplete((prev) => {
      const maxIdx = suggestions.length - 1 + (createName ? 1 : 0);
      const sameStart = prev?.blockStart === blockStart && prev?.triggerStart === trigger.triggerStart;
      return {
        trigger, suggestions, createName, blockStart, triggerStart: trigger.triggerStart,
        activeIdx: sameStart ? Math.min(prev.activeIdx, maxIdx) : 0,
        coords: { top: coords.bottom, left: coords.left },
      };
    });
  }

  function scheduleAutocompleteCheck() {
    if (checkFrameRef.current !== null) return;
    // Read cursor coordinates after CodeMirror finishes updating the view.
    checkFrameRef.current = requestAnimationFrame(() => {
      checkFrameRef.current = null;
      checkAutocomplete();
    });
  }

  useLayoutEffect(() => {
    refreshAutocompleteRef.current = scheduleAutocompleteCheck;
  });

  useLayoutEffect(() => () => {
    refreshAutocompleteRef.current = null;
    cancelAnimationFrame(checkFrameRef.current);
    checkFrameRef.current = null;
  }, [refreshAutocompleteRef]);

  function applyAutocomplete(page) {
    const info = getBlockInfo();
    if (!info) return false;
    const { view, from, blockStart, textBefore } = info;
    const trigger = detectTagTrigger(textBefore);
    if (view.compositionStarted || !trigger || trigger.query !== autocomplete.trigger.query
      || trigger.kind !== autocomplete.trigger.kind || blockStart !== autocomplete.blockStart
      || trigger.triggerStart !== autocomplete.triggerStart) return false;
    const name = page ? pageRefBody(page.page_id) : autocomplete.createName;
    if (!page && autocomplete.createName) {
      invoke("create_page", { pageId: `pages:${autocomplete.createName}` }).catch(console.error);
    }
    const replacement = trigger.kind === "bracket" ? `[[${name}]]` : `#${name}`;
    const start = blockStart + trigger.triggerStart;
    view.dispatch({
      changes: { from: start, to: from, insert: replacement },
      selection: EditorSelection.cursor(start + replacement.length),
      userEvent: "input.complete",
    });
    view.focus();
    clearAutocomplete();
    return true;
  }

  function focusEditorFromChrome(event) {
    if (event.target.closest?.(".cm-editor")) {
      return;
    }
    get()?.focus();
  }

  useEffect(() => {
    activeItemRef.current?.scrollIntoView({ block: "nearest" });
  }, [autocomplete?.activeIdx]);

  useEffect(() => {
    if (!autocomplete) {
      return undefined;
    }

    function handlePointerDown(event) {
      const target = event.target;
      if (rootRef.current?.contains(target) || dropdownRef.current?.contains(target)) {
        return;
      }
      clearAutocomplete();
    }

    document.addEventListener("pointerdown", handlePointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", handlePointerDown, true);
    };
  }, [autocomplete]);

  return (
    <div
      ref={rootRef}
      className={className}
      onMouseDown={focusEditorFromChrome}
      onFocusCapture={() => onFocusChange?.(true)}
      onBlurCapture={(e) => {
        if (
          e.currentTarget.contains(e.relatedTarget)
          || dropdownRef.current?.contains(e.relatedTarget)
        ) {
          return;
        }
        clearAutocomplete();
        onFocusChange?.(false);
      }}
      onMouseUpCapture={scheduleAutocompleteCheck}
      onKeyDownCapture={(e) => {
        if (!autocomplete || e.nativeEvent.isComposing || get()?.compositionStarted) return;
        if (e.key === "ArrowDown") {
          e.preventDefault();
          e.stopPropagation();
          setAutocomplete((prev) => ({
            ...prev,
            activeIdx: Math.min(prev.activeIdx + 1, prev.suggestions.length - 1 + (prev.createName ? 1 : 0)),
          }));
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          e.stopPropagation();
          setAutocomplete((prev) => ({ ...prev, activeIdx: Math.max(prev.activeIdx - 1, 0) }));
        } else if ((e.key === "Enter" && !e.shiftKey) || e.key === "Tab") {
          const isCreate = autocomplete.activeIdx === autocomplete.suggestions.length;
          if (applyAutocomplete(isCreate ? null : autocomplete.suggestions[autocomplete.activeIdx])) {
            e.preventDefault();
            e.stopPropagation();
          }
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          clearAutocomplete();
        }
      }}
    >
      {children}
      {autocomplete && createPortal(
        <ul
          ref={dropdownRef}
          className="autocomplete-dropdown"
          role="listbox"
          style={{ position: "fixed", top: autocomplete.coords.top + 4, left: autocomplete.coords.left }}
        >
          {autocomplete.suggestions.map((page, i) => (
            <li
              key={page.page_id}
              ref={i === autocomplete.activeIdx ? activeItemRef : null}
              className={`autocomplete-item${i === autocomplete.activeIdx ? " autocomplete-item--active" : ""}`}
              role="option"
              onMouseDown={(e) => { e.preventDefault(); applyAutocomplete(page); }}
            >
              <span className="autocomplete-item-title">{pageRefLabel(page)}</span>
              {page.title && page.title !== pageRefLabel(page) ? (
                <span className="autocomplete-item-id">{page.title}</span>
              ) : null}
            </li>
          ))}
          {autocomplete.createName && (
            <li
              ref={autocomplete.activeIdx === autocomplete.suggestions.length ? activeItemRef : null}
              className={`autocomplete-item autocomplete-item--create${autocomplete.activeIdx === autocomplete.suggestions.length ? " autocomplete-item--active" : ""}`}
              role="option"
              onMouseDown={(e) => { e.preventDefault(); applyAutocomplete(null); }}
            >
              <span className="autocomplete-item-title">+ Create "{autocomplete.createName}"</span>
            </li>
          )}
        </ul>,
        document.body,
      )}
    </div>
  );
}
