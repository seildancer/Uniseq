import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { formatDateLabel } from "../utils/streamDates.js";
import { isDiaryStream, readStreamName } from "../utils/streamWorkspace.js";
import "./WorkspaceSearch.css";

const RESULT_LIMIT = 50;
const SCOPES = [
  { value: "all", label: "All" },
  { value: "pages", label: "Pages" },
  { value: "streams", label: "Streams" },
];

export function SearchIcon({ className }) {
  return (
    <svg className={className} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
      <circle cx="10.8" cy="10.8" r="6.1" />
      <path d="m15.3 15.3 4.4 4.4" />
    </svg>
  );
}

function ResultIcon({ stream }) {
  return (
    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {stream ? (
        <>
          <rect x="3.25" y="4.9" width="13.5" height="12" rx="2" />
          <path d="M6.65 3.25v3.4m6.7-3.4v3.4M3.25 8.7h13.5m-9.9 3.25h2.5" />
        </>
      ) : (
        <path d="M5.9 3.25h5.35l3.65 3.65v8.25a1.6 1.6 0 0 1-1.6 1.6H5.9a1.6 1.6 0 0 1-1.6-1.6V4.85a1.6 1.6 0 0 1 1.6-1.6Zm5.35 0V6.9h3.65M7.45 10h4.4m-4.4 3h4.4" />
      )}
    </svg>
  );
}

function SearchExcerpt({ result }) {
  const { snippet, snippet_match: match } = result;
  if (!match) return snippet;
  const [start, end] = match;
  return (
    <>
      {snippet.slice(0, start)}
      <mark>{snippet.slice(start, end)}</mark>
      {snippet.slice(end)}
    </>
  );
}

function SearchResult({ result, id, active, optionRef, diaryLocked, onOpen }) {
  const streamName = readStreamName(result.location);
  const title = streamName ? formatDateLabel(result.title) : result.title;
  const parents = streamName
    ? ["Streams", streamName]
    : ["Pages", ...result.page_id.slice("pages:".length).split("/").slice(0, -1)];
  const showExcerpt = result.snippet && !(diaryLocked && isDiaryStream(streamName));

  return (
    <li
      id={id}
      ref={optionRef}
      className="search-result"
      role="option"
      aria-selected={active}
      onClick={() => onOpen(result)}
    >
      <span className="search-result-icon"><ResultIcon stream={Boolean(streamName)} /></span>
      <span className="search-result-copy">
        <span className="search-result-title" title={title}>{title}</span>
        <span className="search-result-path" title={parents.join(" › ")}>
          {parents.join(" › ")}
        </span>
        {showExcerpt ? (
          <span className="search-result-excerpt"><SearchExcerpt result={result} /></span>
        ) : null}
      </span>
      {active ? <span className="search-result-enter" aria-hidden="true">↵</span> : null}
    </li>
  );
}

export default function WorkspaceSearch({ diaryLocked, workspacePages, onClose, onOpen }) {
  const titleId = useId();
  const listId = useId();
  const dialogRef = useRef(null);
  const inputRef = useRef(null);
  const activeOptionRef = useRef(null);
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState("all");
  const [retry, setRetry] = useState(0);
  const [completed, setCompleted] = useState(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const trimmedQuery = query.trim();
  // A refreshed page list invalidates open results after edits, moves, or deletes.
  const request = useMemo(
    () => ({ args: { pageQuery: trimmedQuery, scope, includeDiaryContent: !diaryLocked, limit: RESULT_LIMIT }, retry }),
    [trimmedQuery, scope, diaryLocked, retry, workspacePages],
  );
  const current = trimmedQuery && completed?.request === request ? completed : null;
  const results = current?.response?.results ?? [];
  const total = current?.response?.total ?? 0;
  const busy = Boolean(trimmedQuery && !current);
  const activeId = results[activeIndex] ? `${listId}-${activeIndex}` : undefined;

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    dialog.showModal();
    inputRef.current.focus();
    return () => dialog.close();
  }, []);

  useEffect(() => {
    if (!request.args.pageQuery) return;
    let active = true;
    const timer = window.setTimeout(async () => {
      try {
        const response = await invoke("search_pages", request.args);
        if (!active) return;
        setActiveIndex(0);
        setCompleted({ request, response });
      } catch {
        if (active) setCompleted({ request, error: true });
      }
    }, 150);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [request]);

  useLayoutEffect(() => {
    activeOptionRef.current?.scrollIntoView({ block: "nearest" });
  }, [current, activeIndex]);

  function handleInputKeyDown(event) {
    if (event.nativeEvent.isComposing || !results.length) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActiveIndex((index) => (index + step + results.length) % results.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      onOpen(results[activeIndex]);
    }
  }

  const status = busy ? "Searching…" : results.length
    ? total > results.length
      ? `Showing ${results.length} of ${total} results`
      : `${total} ${total === 1 ? "result" : "results"}`
    : "";

  return (
    <dialog
      className="workspace-search"
      ref={dialogRef}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <section className="search-panel">
        <header className="search-header">
          <h2 className="search-heading" id={titleId}>Search</h2>
          <button className="search-close" type="button" aria-label="Close search" onClick={onClose}>
            <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
              <path d="m5.5 5.5 9 9m0-9-9 9" />
            </svg>
          </button>
        </header>
        <div className="search-field">
          <SearchIcon />
          <input
            ref={inputRef}
            role="combobox"
            type="text"
            enterKeyHint="go"
            aria-label="Search"
            aria-autocomplete="list"
            aria-expanded={results.length > 0}
            aria-controls={listId}
            aria-activedescendant={activeId}
            autoComplete="off"
            spellCheck={false}
            placeholder="Search pages and streams"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={handleInputKeyDown}
          />
          {query ? (
            <button
              className="search-clear"
              type="button"
              onClick={() => {
                setQuery("");
                inputRef.current.focus();
              }}
            >
              Clear
            </button>
          ) : null}
        </div>
        <div className="search-toolbar">
          <div className="search-scopes" role="group" aria-label="Search scope">
            {SCOPES.map(({ value, label }) => (
              <button key={value} type="button" aria-pressed={scope === value} onClick={() => setScope(value)}>
                {label}
              </button>
            ))}
          </div>
          <span className="search-count" role="status">{status}</span>
        </div>
        <div className="search-body" aria-busy={busy}>
          {!trimmedQuery ? (
            <div className="search-state">
              <p>Enter a title, a path, or words you remember from a note.</p>
            </div>
          ) : busy ? (
            <div className="search-loading" aria-hidden="true">
              <div /><div /><div />
            </div>
          ) : current?.error ? (
            <div className="search-state" role="alert">
              <p className="search-state-title">Search couldn’t finish</p>
              <button
                className="search-retry"
                type="button"
                onClick={() => {
                  setRetry((value) => value + 1);
                  inputRef.current.focus();
                }}
              >
                Try again
              </button>
            </div>
          ) : total === 0 ? (
            <div className="search-state" role="status">
              <p className="search-state-title">No matches</p>
              {scope === "all" ? (
                <p>Try fewer words or a different spelling.</p>
              ) : (
                <button
                  className="search-retry"
                  type="button"
                  onClick={() => {
                    setScope("all");
                    inputRef.current.focus();
                  }}
                >
                  Search all
                </button>
              )}
            </div>
          ) : null}
          <ul className="search-results" id={listId} role="listbox" aria-label="Search results" hidden={!results.length}>
            {results.map((result, index) => (
              <SearchResult
                key={result.page_id}
                result={result}
                id={`${listId}-${index}`}
                active={index === activeIndex}
                optionRef={index === activeIndex ? activeOptionRef : undefined}
                diaryLocked={diaryLocked}
                onOpen={onOpen}
              />
            ))}
          </ul>
        </div>
        <footer className="search-footer">
          <span className="search-privacy">
            {diaryLocked ? (
              <>
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
                  <rect x="3.4" y="7.1" width="9.2" height="6.3" rx="1.35" />
                  <path d="M5.6 7.1V5a2.4 2.4 0 1 1 4.8 0v2.1" />
                </svg>
                Diary text is locked
              </>
            ) : null}
          </span>
          <span className="search-keys" aria-hidden="true">
            <span><kbd>↑</kbd><kbd>↓</kbd> Move</span>
            <span><kbd>Enter</kbd> Open</span>
            <span><kbd>Esc</kbd> Close</span>
          </span>
        </footer>
      </section>
    </dialog>
  );
}
