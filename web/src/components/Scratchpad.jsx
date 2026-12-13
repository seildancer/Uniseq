import { useContext, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { WorkspaceContext } from "../WorkspaceContext.js";
import { useEditorPersistence } from "../hooks/useEditorPersistence.js";
import { trackEditorActivity } from "../utils/editorActivity.js";

const HEIGHT_KEY = "scratchpadHeight";
const MIN_HEIGHT = 68;
const DEFAULT_HEIGHT = 104;
const MAX_HEIGHT_RATIO = 0.6;
const EMPTY_DOCUMENT = { text: "", revision: null };

function ScratchpadText({ root, snapshot, labelId, onReload, onPersisted, onError }) {
  const fieldRef = useRef(null);
  const flushRef = useRef(null);
  const onMarkdownUpdatedRef = useRef(null);
  const current = useRef(null);
  current.current = { revision: snapshot.revision, onReload };

  useEditorPersistence({
    get() {
      const field = fieldRef.current;
      return field && { replaceExternalText: (text) => { field.value = text; } };
    },
    text: snapshot.text,
    revision: snapshot.revision,
    flushRef,
    onMarkdownUpdatedRef,
    onPersisted,
    async write(text, expectedRevision) {
      try {
        return await invoke("write_scratchpad_content", { root, text, expectedRevision });
      } catch (error) {
        onError?.(error);
        throw error;
      }
    },
  });

  useLayoutEffect(() => {
    const field = fieldRef.current;
    const activity = trackEditorActivity({
      root,
      pageId: "scratchpad",
      register: (args) => invoke("register_sync_editor", args),
      unregister: (args) => invoke("unregister_sync_editor", args),
      save: () => flushRef.current?.(),
      async refresh(revision) {
        const matches = () => revision?.content_hash === current.current.revision?.content_hash
          && revision?.len_bytes === current.current.revision?.len_bytes;
        if (!matches()) await current.current.onReload();
        return matches();
      },
    });
    let ready = false;
    let focusRequest = 0;

    async function focus() {
      const request = ++focusRequest;
      const registered = await activity.focus();
      if (request === focusRequest) ready = registered;
    }

    function blur() {
      focusRequest += 1;
      ready = false;
      void activity.blur().catch(console.error);
    }

    function guardInput(event) {
      if (!ready) event.preventDefault();
    }

    function onWindowFocus() {
      if (document.activeElement === field) void focus();
    }

    field.addEventListener("focus", focus);
    field.addEventListener("blur", blur);
    field.addEventListener("beforeinput", guardInput);
    window.addEventListener("focus", onWindowFocus);
    window.addEventListener("blur", blur);
    return () => {
      field.removeEventListener("focus", focus);
      field.removeEventListener("blur", blur);
      field.removeEventListener("beforeinput", guardInput);
      window.removeEventListener("focus", onWindowFocus);
      window.removeEventListener("blur", blur);
      void activity.close().catch(console.error);
    };
  }, [root]);

  const lineEnding = snapshot.text.match(/\r\n|\r|\n/)?.[0] ?? "\n";
  return (
    <textarea
      ref={fieldRef}
      className="scratchpad-text"
      aria-labelledby={labelId}
      defaultValue={snapshot.text}
      placeholder="Jot a note…"
      rows={1}
      spellCheck={false}
      onChange={(event) => onMarkdownUpdatedRef.current(event.target.value.replace(/\n/g, lineEnding))}
    />
  );
}

export default function Scratchpad({ onError }) {
  const root = useContext(WorkspaceContext).replaceAll("\\", "/");
  const id = useId();
  const scratchpadRef = useRef(null);
  const toggleRef = useRef(null);
  const panelRef = useRef(null);
  const dragRef = useRef(null);
  const errorRef = useRef(onError);
  errorRef.current = onError;
  const loadRef = useRef(null);
  const [snapshot, setSnapshot] = useState(null);
  const [readFailed, setReadFailed] = useState(false);
  const [expanded, setExpanded] = useState(true);
  const [preferredHeight, setPreferredHeight] = useState(() => {
    const savedHeight = Number(localStorage.getItem(HEIGHT_KEY));
    return Number.isFinite(savedHeight) && savedHeight >= MIN_HEIGHT ? savedHeight : DEFAULT_HEIGHT;
  });
  const [dragHeight, setDragHeight] = useState(null);
  const [maxHeight, setMaxHeight] = useState(MIN_HEIGHT);
  const height = dragHeight ?? preferredHeight;

  useLayoutEffect(() => {
    const scratchpad = scratchpadRef.current;
    const container = scratchpad.parentElement;
    function measure() {
      setMaxHeight(Math.max(MIN_HEIGHT, Math.floor(container.clientHeight * MAX_HEIGHT_RATIO)));
    }
    const observer = new ResizeObserver(measure);
    observer.observe(container);
    measure();
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    let active = true;
    let sequence = 0;
    async function load(immediate = false) {
      const request = ++sequence;
      try {
        const content = await invoke("scratchpad_content", { root });
        if (!active || request !== sequence) return;
        const apply = () => {
          setSnapshot(content ?? EMPTY_DOCUMENT);
          setReadFailed(false);
        };
        if (immediate) flushSync(apply);
        else apply();
      } catch (error) {
        if (!active || request !== sequence) return;
        setReadFailed(true);
        errorRef.current?.(error);
      }
    }
    loadRef.current = load;
    const subscription = listen("scratchpad-changed", ({ payload }) => {
      if (active && payload === root) void load();
    }).catch(console.error);
    void load();
    return () => {
      active = false;
      loadRef.current = null;
      void subscription.then((unlisten) => unlisten?.());
    };
  }, [root]);

  function clampHeight(value) {
    return Math.min(maxHeight, Math.max(MIN_HEIGHT, Math.round(value)));
  }

  function rememberHeight(value) {
    setPreferredHeight(value);
    localStorage.setItem(HEIGHT_KEY, String(value));
  }

  function startResize(event) {
    if (!event.isPrimary || event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    const startHeight = panelRef.current.offsetHeight;
    dragRef.current = {
      pointerId: event.pointerId,
      startY: event.clientY,
      startHeight,
    };
    setDragHeight(startHeight);
  }

  function moveResize(event) {
    const drag = dragRef.current;
    if (drag?.pointerId !== event.pointerId) return;
    drag.height = clampHeight(drag.startHeight + event.clientY - drag.startY);
    setDragHeight(drag.height);
  }

  function endResize(event) {
    const drag = dragRef.current;
    if (drag?.pointerId !== event.pointerId) return;
    if (drag.height !== undefined && drag.height !== drag.startHeight) {
      rememberHeight(clampHeight(drag.height));
    }
    dragRef.current = null;
    setDragHeight(null);
  }

  function resizeWithKey(event) {
    const currentHeight = panelRef.current.offsetHeight;
    const heights = {
      ArrowUp: currentHeight - 16,
      ArrowDown: currentHeight + 16,
      Home: MIN_HEIGHT,
      End: maxHeight,
    };
    if (!Object.hasOwn(heights, event.key)) return;
    event.preventDefault();
    rememberHeight(clampHeight(heights[event.key]));
  }

  function collapse() {
    // Keep the toggle reachable when collapsing a partially scrolled pad.
    scratchpadRef.current.parentElement.scrollTop = 0;
    toggleRef.current.focus({ preventScroll: true });
    setExpanded(false);
  }

  function handleKeyDown(event) {
    if (!expanded || event.key !== "Escape" || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.stopPropagation();
    collapse();
  }

  return (
    <div ref={scratchpadRef} className="scratchpad" onKeyDown={handleKeyDown}>
      <button
        ref={toggleRef}
        className="scratchpad-toggle"
        type="button"
        aria-expanded={expanded}
        aria-controls={id}
        onClick={expanded ? collapse : () => setExpanded(true)}
      >
        <span id={`${id}-title`}>Scratchpad</span>
        <svg className="scratchpad-chevron" viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
          <path d="m4 6 4 4 4-4" />
        </svg>
      </button>
      <section
        id={id}
        ref={panelRef}
        aria-labelledby={`${id}-title`}
        className="scratchpad-surface"
        hidden={!expanded}
        style={{ height: Math.min(height, maxHeight) }}
      >
        {snapshot ? (
          <ScratchpadText
            root={root}
            snapshot={snapshot}
            labelId={`${id}-title`}
            onReload={() => loadRef.current?.(true)}
            onPersisted={setSnapshot}
            onError={onError}
          />
        ) : readFailed ? (
          <button className="scratchpad-retry" type="button" onClick={() => void loadRef.current?.()}>
            Retry loading Scratchpad
          </button>
        ) : <p className="scratchpad-loading" role="status">Loading Scratchpad…</p>}
        <div
          className="scratchpad-resizer"
          role="separator"
          tabIndex={0}
          aria-label="Resize Scratchpad"
          aria-orientation="horizontal"
          aria-controls={id}
          aria-valuemin={MIN_HEIGHT}
          aria-valuemax={maxHeight}
          aria-valuenow={Math.min(height, maxHeight)}
          onPointerDown={startResize}
          onPointerMove={moveResize}
          onPointerUp={endResize}
          onLostPointerCapture={endResize}
          onKeyDown={resizeWithKey}
        />
      </section>
    </div>
  );
}
