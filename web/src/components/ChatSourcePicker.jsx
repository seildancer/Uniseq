import { useEffect, useId, useLayoutEffect, useRef } from "react";
import { aiChatScopeLabel, sameAiChatContext } from "../utils/aiChat.js";

function SourceIcon({ back = false }) {
  return (
    <svg width="18" height="18" viewBox="0 0 20 20" aria-hidden="true" fill="none"
      stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <path d={back
        ? "M16 10H4m5-5-5 5 5 5"
        : "M3 6h14m-3.5-3.5L17 6l-3.5 3.5M17 14H3m3.5-3.5L3 14l3.5 3.5"} />
    </svg>
  );
}

export default function ChatSourcePicker({
  phase, setPhase, title, selected, streamNames = [], dualStreamNames = [], renderPagePicker,
  busy, truncated, onChange,
}) {
  const id = useId();
  const open = phase === "open";
  const trigger = useRef(null);
  const menu = useRef(null);
  const backButton = useRef(null);

  useLayoutEffect(() => {
    const panel = menu.current;
    if (phase === "open") {
      backButton.current.focus({ preventScroll: true });
      return;
    }
    if (phase !== "closing") return;
    if (panel.contains(document.activeElement) || document.activeElement?.matches("body, [data-chat-back]")) {
      trigger.current.focus({ preventScroll: true });
    }

    // Keep the tree only through the fade-out. Reduced motion skips the transition.
    const fade = panel.getAnimations().find((item) => item.transitionProperty === "opacity");
    if (!fade) {
      setPhase("closed");
      return;
    }
    fade.onfinish = fade.oncancel = () => setPhase("closed");
    return () => { fade.onfinish = fade.oncancel = null; };
  }, [phase, setPhase]);

  useEffect(() => {
    if (!open) return;
    const panel = menu.current;
    const button = trigger.current;
    function dismissOutside(event) {
      // Let the chat header handle Back even when it receives focus before the click.
      if (event.target.closest?.("[data-chat-back]")) return;
      if (!panel.contains(event.target) && !button.contains(event.target)) setPhase("closing");
    }
    document.addEventListener("click", dismissOutside, true);
    document.addEventListener("focusin", dismissOutside, true);
    return () => {
      document.removeEventListener("click", dismissOutside, true);
      document.removeEventListener("focusin", dismissOutside, true);
    };
  }, [open, setPhase]);

  function close() {
    setPhase("closing");
  }

  function choose(source) {
    close();
    if (!busy && !sameAiChatContext(source, selected)) onChange(source);
  }

  function navigate(event) {
    if (!open) return;
    const row = event.target.closest(".page-tree-row");
    const toggle = row?.querySelector("button.page-tree-toggle");
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const items = [...menu.current.querySelectorAll(".stream-list-btn, .page-tree-item")];
      const index = items.indexOf(row?.querySelector(".page-tree-item") ?? event.target);
      if (event.key === "ArrowDown") (items[index + 1] ?? backButton.current).focus();
      else if (index === 0) backButton.current.focus();
      else items.at(index < 0 ? -1 : index - 1)?.focus();
    } else if (event.key === "ArrowRight" && toggle) {
      if (toggle.getAttribute("aria-expanded") === "false") toggle.click();
      else row.nextElementSibling?.querySelector(".page-tree-item")?.focus();
    } else if (event.key === "ArrowLeft" && row) {
      if (toggle?.getAttribute("aria-expanded") === "true") toggle.click();
      else row.closest(".page-tree--nested")?.previousElementSibling?.querySelector(".page-tree-item")?.focus();
    } else return;
    event.preventDefault();
  }

  const streams = streamNames.map((name) => ({ kind: "stream_single", stream_name: name }));
  if (dualStreamNames.length === 2) streams.push({ kind: "stream_dual", stream_names: dualStreamNames });

  return (
    <div className="ai-source" onKeyDown={navigate}>
      <div className="ai-source-prompt" inert={open ? "" : undefined}>
        <h1>
          {selected ? "Let’s talk about" : "What would you like to talk about?"}{" "}
          <button
            type="button"
            ref={trigger}
            className="ai-source-trigger"
            aria-expanded={open}
            aria-controls={id}
            aria-description="Choose a page or stream"
            aria-disabled={busy}
            title={selected ? aiChatScopeLabel(selected) : undefined}
            onClick={() => { if (!busy) setPhase("open"); }}
          >
            <span>{title}</span>
            <SourceIcon />
          </button>
        </h1>
        {truncated && <small>Some notes were trimmed to fit.</small>}
      </div>
      <div
        id={id}
        className="ai-source-picker"
        ref={menu}
        role="group"
        aria-label="Chat sources"
        inert={open ? undefined : ""}
      >
        <button
          ref={backButton}
          className="ai-icon-button ai-source-back"
          type="button"
          onClick={close}
        >
          <SourceIcon back />
          Back
        </button>
        {phase !== "closed" && (
          <div className="ai-source-menu">
            {streams.length > 0 && (
              <section>
                <h2>Streams</h2>
                <ul className="stream-list">
                  {streams.map((source) => (
                    <li key={JSON.stringify(source)} className="stream-row">
                      <button
                        type="button"
                        className="stream-list-btn"
                        aria-pressed={sameAiChatContext(source, selected)}
                        onClick={() => choose(source)}
                      >
                        {aiChatScopeLabel(source)}
                      </button>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            {renderPagePicker && (
              <section>
                <h2>Pages</h2>
                {renderPagePicker((page_id) => choose({ kind: "page", page_id }))}
              </section>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
