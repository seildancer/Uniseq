import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import pageLeafName from "../utils/pageLeafName";
import { pageRefBody, pageRefLabel } from "../utils/pageRefs.js";
import { completePageReference, pageTriggerAtCursor } from "../utils/pageAutocomplete.js";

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
  const finishingCompositionRef = useRef(false);

  function clearAutocomplete() {
    cancelAnimationFrame(checkFrameRef.current);
    checkFrameRef.current = null;
    setAutocomplete(null);
  }

  function checkAutocomplete() {
    const view = get();
    const trigger = pageTriggerAtCursor(view);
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
    const coords = view.coordsAtPos(trigger.to);
    if (!coords) { setAutocomplete(null); return; }
    setAutocomplete((prev) => {
      const maxIdx = suggestions.length - 1 + (createName ? 1 : 0);
      const sameStart = prev?.trigger.from === trigger.from && prev.trigger.kind === trigger.kind;
      return {
        trigger, suggestions, createName,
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
    const name = page ? pageRefBody(page.page_id) : autocomplete.createName;
    // Native contenteditable may briefly blur to commit the IME. Keep this
    // inside the current editing session, including its pending save.
    finishingCompositionRef.current = true;
    try {
      if (!completePageReference(get(), autocomplete.trigger, name)) return false;
    } finally {
      finishingCompositionRef.current = false;
    }
    if (!page) {
      invoke("create_page", { pageId: `pages:${name}` }).catch(console.error);
    }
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
      onFocusCapture={() => {
        if (!finishingCompositionRef.current) onFocusChange?.(true);
      }}
      onBlurCapture={(e) => {
        if (
          finishingCompositionRef.current
          || e.currentTarget.contains(e.relatedTarget)
          || dropdownRef.current?.contains(e.relatedTarget)
        ) {
          return;
        }
        clearAutocomplete();
        onFocusChange?.(false);
      }}
      onMouseUpCapture={scheduleAutocompleteCheck}
      onKeyDownCapture={(e) => {
        // Leave IME keystrokes alone. Android can keep a composition open even
        // when the user explicitly taps a suggestion or uses a shortcut.
        if (!autocomplete || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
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
        } else if (!e.shiftKey && (e.key === "Enter" || e.key === "Tab")) {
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
          // Portal events still reach the page and stream handlers that focus
          // the end of the editor. Keep the caret on the trigger until click.
          onPointerDown={(event) => event.stopPropagation()}
          onMouseDown={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
        >
          {autocomplete.suggestions.map((page, i) => (
            <li
              key={page.page_id}
              ref={i === autocomplete.activeIdx ? activeItemRef : null}
              className={`autocomplete-item${i === autocomplete.activeIdx ? " autocomplete-item--active" : ""}`}
              role="option"
              aria-selected={i === autocomplete.activeIdx}
              onClick={() => applyAutocomplete(page)}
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
              aria-selected={autocomplete.activeIdx === autocomplete.suggestions.length}
              onClick={() => applyAutocomplete(null)}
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
