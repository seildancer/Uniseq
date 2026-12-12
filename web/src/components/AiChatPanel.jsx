import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import AiMemory from "./AiMemory.jsx";
import ReactMarkdown from "react-markdown";
import breaks from "remark-breaks";
import gfm from "remark-gfm";
import { filterSources, linkNoteCitations, retrievalStatus, sourceLabel, sourceReason } from "../utils/aiChat.js";
import "./AiChatPanel.css";
import { MobilePanelGradient } from "./MobilePanelGradient.jsx";

const markdownPlugins = [gfm, breaks];
const markdownComponents = {
  // Rendering an answer or a synced message must never fetch remote images.
  img: ({ alt }) => alt || null,
  a: ({ node, ...props }) => <a {...props} target="_blank" rel="noopener noreferrer" />,
  table: ({ node, ...props }) => (
    <div className="ai-table-scroll" tabIndex={0} role="region" aria-label="Table">
      <table {...props} />
    </div>
  ),
};
const invalidNoteName = /[\\/:*?"<>|]/;
const temporaryNotice = "Temporary chats skip history, workspace memory and embeddings. OpenAI receives messages and selected notes.";
const webNotice = "For this message, OpenAI can send searches based on your conversation to external search providers. Web search ends before new note excerpts are shared.";

function sessionDate(value) {
  const date = /^\d+$/.test(value) ? new Date(Number(value) * 1000) : new Date(value);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleDateString();
}

const ICON_PATHS = {
  close: "m5 5 10 10M15 5 5 15",
  split: "M3 4h14v12H3zM11 4v12",
  key: "M12 3a4 4 0 1 1-2.9 6.8L4 15.9V18H2v-4l6.9-6.9A4 4 0 0 1 12 3Z",
  plus: "M10 4v12M4 10h12",
  chevron: "m6 8 4 4 4-4",
  back: "m11 5-5 5 5 5M6 10h10",
  memory: "M3 3h10a3 3 0 0 1 3 3v11H6a3 3 0 0 1-3-3V3Zm0 11a3 3 0 0 1 3-3h10M7 6h5M7 8h3",
  history: "M3 6v4h4M3.6 10a6.5 6.5 0 1 1 1.8 4.5M10 6v4l3 2",
  send: "M10 16V4M5 9l5-5 5 5",
  stop: "M6 6h8v8H6z",
  copy: "M7 7h9v9H7zM4 12V4h8",
  save: "M5 3h10v14l-5-3-5 3z",
  lock: "M6 8V6a4 4 0 0 1 8 0v2M5 8h10v9H5z",
  web: "M2 10a8 8 0 1 0 16 0 8 8 0 1 0-16 0M2 10h16M10 2C6 6 6 14 10 18C14 14 14 6 10 2Z",
  eye: "M2 10s3-5 8-5 8 5 8 5-3 5-8 5-8-5-8-5Zm8-2a2 2 0 1 0 0 4 2 2 0 0 0 0-4",
};

function Icon({ name }) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 20 20"
      fill="none"
      aria-hidden="true"
    >
      {name === "more" ? (
        <g fill="currentColor">
          <circle cx="4" cy="10" r="1" />
          <circle cx="10" cy="10" r="1" />
          <circle cx="16" cy="10" r="1" />
        </g>
      ) : (
        <path
          d={ICON_PATHS[name]}
          stroke="currentColor"
          strokeWidth="1.4"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      )}
    </svg>
  );
}

function IconButton({ icon, label, ...props }) {
  return (
    <button
      className="ai-icon-button"
      type="button"
      aria-label={label}
      title={label}
      {...props}
    >
      <Icon name={icon} />
    </button>
  );
}

function EmbeddingSetting({ root, entering, disabled }) {
  const [enabled, setEnabled] = useState(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    let active = true;
    invoke("get_ai_embedding_enabled", { root }).then(
      (saved) => { if (active) setEnabled(saved === true); },
      () => { if (active) setError("Could not check semantic search settings. Reopen settings to try again."); },
    );
    return () => { active = false; };
  }, [root]);

  async function toggle() {
    if (disabled || saving || enabled === null) return;
    setSaving(true);
    setError("");
    try {
      const saved = await invoke("set_ai_embedding_enabled", { root, enabled: !enabled });
      setEnabled(saved === true);
    } catch {
      setError("Could not save this setting. Please try again.");
    } finally {
      setSaving(false);
    }
  }

  if (error && enabled === null) return <p role="alert">{error}</p>;
  if (enabled === null || (entering && !enabled)) return null;
  return (
    <section className="ai-embedding-setting" aria-label="Semantic search">
      <h3>Semantic search <span>{enabled ? "On" : "Off"}</span></h3>
      <p id="ai-embedding-disclosure">
        Find notes with similar meanings in this workspace on this device. During semantic searches in regular chats,
        Uniseq sends questions and the contents of every Page and Stream except Diary to OpenAI
        in batches. Embedding charges apply. Vectors are cached locally and updated as notes change.
      </p>
      {enabled && <p role="status">If you change your API key, enable semantic search again for this workspace.</p>}
      <button
        type="button"
        className="ai-soft-button"
        aria-describedby="ai-embedding-disclosure"
        disabled={disabled || saving}
        onClick={toggle}
      >
        {saving ? "Saving…" : enabled ? "Disable and clear embedding cache" : "Enable semantic search"}
      </button>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function KeySetup({ root, apiKey, onSave, onDone, disabled, loadError, isMobile, modelError, models, onRefreshModels }) {
  const [replacing, setReplacing] = useState(false);
  const [value, setValue] = useState("");
  const [visible, setVisible] = useState(false);
  const [problem, setProblem] = useState("");
  const [saving, setSaving] = useState(false);
  const inputRef = useRef(null);
  const entering = !apiKey || replacing;

  useEffect(() => {
    if (entering && !isMobile) inputRef.current?.focus();
  }, [entering, isMobile]);

  async function saveKey(key) {
    if (saving || disabled) return;
    setSaving(true);
    setProblem("");
    try {
      await onSave(key);
      setValue("");
      setReplacing(false);
      onDone();
    } catch {
      setProblem("Could not save your API key on this device. Please try again.");
    } finally {
      setSaving(false);
    }
  }

  function save(event) {
    event.preventDefault();
    const key = value.trim();
    if (!key) {
      setProblem("Paste an API key to continue.");
      return;
    }
    void saveKey(key);
  }

  return (
    <div className="ai-connection">
      {entering ? (
        <form className="ai-key-setup" onSubmit={save}>
          <div className="ai-connection-mark" aria-hidden="true">
            <Icon name="lock" />
          </div>
          <h2>{replacing ? "Replace your key" : "Connect OpenAI"}</h2>
          <p>
            {replacing
              ? "Your current key stays saved until you replace it."
              : "Selected notes and messages are sent to OpenAI when you chat."}
          </p>
          <div className="ai-key-entry">
            <input
              ref={inputRef}
              type={visible ? "text" : "password"}
              value={value}
              aria-label="OpenAI API key"
              placeholder="Paste your API key"
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              disabled={disabled || saving}
              onChange={(event) => {
                setValue(event.target.value);
                setProblem("");
              }}
            />
            <IconButton
              icon="eye"
              label={visible ? "Hide key" : "Show key"}
              aria-pressed={visible}
              onClick={() => setVisible(!visible)}
            />
          </div>
          {(problem || loadError) && (
            <p className="ai-error" role="alert">
              {problem || loadError}
            </p>
          )}
          <button
            className="ai-solid-button"
            type="submit"
            disabled={disabled || saving || !value.trim()}
          >
            {saving ? "Saving…" : replacing ? "Replace key" : "Save key"}
          </button>
          {replacing ? (
            <button
              className="ai-text-button"
              type="button"
              disabled={saving}
              onClick={() => {
                setReplacing(false);
                setValue("");
              }}
            >
              Cancel
            </button>
          ) : (
            <a className="ai-text-button" href="https://platform.openai.com/api-keys" target="_blank" rel="noopener noreferrer">
              Get an API key <span aria-hidden="true">&#8599;</span>
            </a>
          )}
          <small>
            Your key is saved on this device.
          </small>
        </form>
      ) : (
        <div className="ai-key-saved">
          <div className="ai-connection-mark" aria-hidden="true">
            <Icon name="lock" />
          </div>
          <h2>OpenAI</h2>
          <p>
            <span className="ai-saved-dot" /> Key saved on this device
          </p>
          <p role="status">{modelError ? "Could not verify model access."
            : models === null ? "Checking model access…"
            : models.length ? "Models available" : "No compatible models available"}</p>
          {modelError && <button className="ai-text-button" type="button" onClick={onRefreshModels}>Check again</button>}
          <div className="ai-key-mask" aria-label="API key is hidden">
            &#8226;&#8226;&#8226;&#8226; &#8226;&#8226;&#8226;&#8226;
            &#8226;&#8226;&#8226;&#8226;
          </div>
          <div className="ai-key-actions">
            <button
              className="ai-soft-button"
              type="button"
              disabled={disabled || saving}
              onClick={() => setReplacing(true)}
            >
              Replace key
            </button>
            <button
              className="ai-text-button"
              type="button"
              disabled={disabled || saving}
              onClick={() => void saveKey("")}
            >
              Remove
            </button>
          </div>
          {problem && <p className="ai-error" role="alert">{problem}</p>}
        </div>
      )}
      <EmbeddingSetting key={root} root={root} entering={entering} disabled={saving || disabled} />
    </div>
  );
}

const sourceBatch = 8;

function MessageSources({ sources, cited, onOpenSource }) {
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState("");
  const [limit, setLimit] = useState(sourceBatch);
  const matches = open ? filterSources([...cited, ...sources.filter((s) => !s.cited)], filter) : [];
  return (
    <details className="ai-note-sources" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Sources · {cited.length} cited of {sources.length} provided</summary>
      {open && (
        <>
          {sources.length > sourceBatch && (
            <input
              className="ai-source-filter"
              type="search"
              value={filter}
              aria-label="Filter sources by page, date, reason or citation number"
              placeholder="Page, date, reason or [number]"
              onChange={(event) => {
                setFilter(event.target.value);
                setLimit(sourceBatch);
              }}
            />
          )}
          {!matches.length && <p role="status">No matching sources.</p>}
          {matches.slice(0, limit).map((source) => (
            <button
              key={source.number}
              type="button"
              className="ai-source-row"
              onClick={() => onOpenSource(source)}
            >
              <span>[{source.number}]</span>
              <span>
                <span className="ai-source-label" title={sourceLabel(source)}>{sourceLabel(source)}</span>
                <small>
                  {source.cited ? "Cited" : "Uncited"}
                  {sourceReason(source) && ` · ${sourceReason(source)}`}
                </small>
              </span>
            </button>
          ))}
          {matches.length > limit && (
            <button type="button" className="ai-source-more" onClick={() => setLimit(limit + sourceBatch)}>
              Show more ({matches.length - limit} remaining)
            </button>
          )}
        </>
      )}
    </details>
  );
}

const ChatMessage = memo(function ChatMessage({ message, streaming, pendingLabel, onSave, onOpenSource }) {
  const sources = !streaming && message.role === "assistant" ? message.sources ?? [] : [];
  const cited = sources.filter((source) => source.cited);
  const citationButton = ({ node, children }) => {
    const source = cited.find((s) => s.number === node.properties.sourceNumber);
    if (!source) return children;
    return (
      <button type="button" className="ai-citation" title={[sourceLabel(source), sourceReason(source)].filter(Boolean).join(" · ")}
        aria-label={`Open source ${source.number}, ${sourceLabel(source)}`}
        onClick={() => onOpenSource(source)}>{children}</button>
    );
  };
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState("");
  const copyTimerRef = useRef(null);
  useEffect(() => () => clearTimeout(copyTimerRef.current), []);

  async function copy() {
    try {
      await navigator.clipboard.writeText(message.content);
      setCopied(true);
      setCopyError("");
      clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopied(false), 1800);
    } catch {
      setCopyError("Could not copy. Select the text to copy it.");
    }
  }

  if (!message.content && !streaming) return null;
  return (
    <article className={`ai-message ai-message--${message.role}`}>
      <div className="ai-message-body">
        {message.content ? (
          <ReactMarkdown
            remarkPlugins={markdownPlugins}
            rehypePlugins={cited.length ? [() => (tree) => linkNoteCitations(tree, cited)] : []}
            components={cited.length ? { ...markdownComponents, button: citationButton } : markdownComponents}
          >
            {message.content}
          </ReactMarkdown>
        ) : (
          <span className="ai-thinking" aria-hidden="true">
            <i /><i /><i />
            <span>{pendingLabel}</span>
          </span>
        )}
        {streaming && message.content && (
          <span className="ai-stream-cursor" aria-hidden="true" />
        )}
      </div>
      {sources.length > 0 && (
        <MessageSources sources={sources} cited={cited} onOpenSource={onOpenSource} />
      )}
      {message.references && !streaming && (
        <details className="ai-message-body">
          <summary>Notes provided</summary>
          <p>{message.references}</p>
        </details>
      )}
      {message.role === "assistant" && message.content && !streaming && (
        <div className="ai-message-actions">
          <IconButton
            icon="copy"
            label={copied ? "Copied" : "Copy answer"}
            onClick={copy}
          />
          <button className="ai-text-button ai-save-action" type="button" onClick={() => onSave(message.content)}>
            <Icon name="save" /> Save to note
          </button>
          {copied && <span role="status">Copied</span>}
        </div>
      )}
      {copyError && (
        <p className="ai-error" role="status">
          {copyError}
        </p>
      )}
    </article>
  );
});

export default function AiChatPanel({
  workspaceRoot,
  searchNotice,
  webSearch,
  onToggleWeb,
  retrieval,
  isOpen,
  isMobile,
  isPrivate,
  activeSessionId,
  currentPageId,
  savePages = [],
  previewSummary,
  truncated,
  messages,
  draft,
  apiKey,
  keyLoading,
  keyError,
  model,
  models,
  modelError,
  loadingSession,
  sending,
  stopping,
  requestReady,
  error,
  responseStatus,
  canRetry,
  onWindowDrag,
  canSplit,
  split,
  onToggleSplit,
  historyRevision,
  onRefreshHistory,
  onRefreshModels,
  onOpenNote,
  onOpenSource,
  onClose,
  onNewChat,
  onSelectSession,
  onDeleteSession,
  onDraftChange,
  onApiKeyChange,
  onModelChange,
  onSubmit,
  onStop,
  onRetry,
  onSaveToNote,
}) {
  const dialogRef = useRef(null);
  const transcriptRef = useRef(null);
  const textareaRef = useRef(null);
  const desktopPreviousFocusRef = useRef(document.activeElement);
  const followRef = useRef(true);
  const headingRef = useRef(null);
  const previousActionRef = useRef(null);
  const [view, setView] = useState("chat");
  const [sessions, setSessions] = useState([]);
  const [historyState, setHistoryState] = useState("loading");
  const [showLatest, setShowLatest] = useState(false);
  const [saveContent, setSaveContent] = useState("");
  const [saveTitle, setSaveTitle] = useState("AI notes");
  const [saveParent, setSaveParent] = useState("");
  const [savingNote, setSavingNote] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [savedNote, setSavedNote] = useState("");
  const [deleteTarget, setDeleteTarget] = useState(null);
  const newThread = messages.length === 0;
  const needsSetup = view === "chat" && !apiKey && newThread;
  const busy = sending || loadingSession;
  const pendingLabel = sending && !messages.at(-1)?.content
    ? stopping ? "Stopping response" : retrievalStatus(retrieval)
    : "";
  function openView(nextView) {
    previousActionRef.current = document.activeElement;
    setView(nextView);
  }

  useEffect(() => {
    if (!isOpen || isPrivate || view !== "history") return;
    let active = true;
    setHistoryState("loading");
    invoke("list_ai_chat_sessions").then(
      (list) => {
        if (!active) return;
        setSessions(list);
        setHistoryState("ready");
      },
      () => { if (active) setHistoryState("error"); },
    );
    return () => { active = false; };
  }, [isOpen, isPrivate, view, historyRevision]);

  const previewSave = useCallback((content) => {
    const firstLine = content.split("\n").find((line) => line.trim()) ?? "";
    const title = firstLine.trim().replace(/^#+\s*/, "").replace(/[\\/:*?"<>|]/g, "").trim();
    setSaveTitle(title.slice(0, 72).trim() || "AI notes");
    setSaveParent(currentPageId);
    setSaveContent(content);
    setSaveError("");
    openView("save");
  }, [currentPageId]);

  function returnToChat() {
    setView("chat");
  }
  function newChat(privateMode = isPrivate, preserveDraft = false) {
    onNewChat(privateMode, preserveDraft);
    returnToChat();
  }
  function jumpToLatest() {
    followRef.current = true;
    transcriptRef.current?.scrollTo({
      top: transcriptRef.current.scrollHeight,
      behavior: "smooth",
    });
    setShowLatest(false);
  }
  async function saveNote(event) {
    event.preventDefault();
    setSavingNote(true);
    setSaveError("");
    try {
      const pageId = await onSaveToNote({
        content: saveContent,
        title: saveTitle,
        parentPageId: saveParent,
      });
      setSavedNote(pageId);
      returnToChat();
    } catch (problem) {
      setSaveError(problem.message);
    } finally {
      setSavingNote(false);
    }
  }

  useLayoutEffect(() => {
    followRef.current = true;
  }, [activeSessionId, messages[0]?.content]);
  useLayoutEffect(() => {
    const el = transcriptRef.current;
    if (!el) return;
    if (followRef.current) {
      el.scrollTop = el.scrollHeight;
      setShowLatest(false);
    } else setShowLatest(true);
  }, [messages, sending, activeSessionId, view, pendingLabel]);
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (el) {
      el.style.height = "auto";
      el.style.height = `${Math.min(el.scrollHeight, 144)}px`;
    }
  }, [draft, view, needsSetup, newThread]);
  useLayoutEffect(() => {
    if (view !== "chat") {
      headingRef.current?.focus();
    } else if (previousActionRef.current) {
      const previous = previousActionRef.current;
      previousActionRef.current = null;
      const controls = [...dialogRef.current.querySelectorAll("button, summary")];
      const label = previous.getAttribute("aria-label") || previous.textContent.trim();
      const replacement = controls.find((item) =>
        (item.getAttribute("aria-label") || item.textContent.trim()) === label,
      );
      (previous.isConnected ? previous : replacement || dialogRef.current)?.focus();
    }
  }, [view]);
  useEffect(() => {
    if (!isOpen) return;
    const previous = isMobile ? document.activeElement : desktopPreviousFocusRef.current;
    const panel = dialogRef.current;
    if (!panel?.contains(document.activeElement)) {
      const target =
        !isMobile && apiKey && !loadingSession ? textareaRef.current : panel;
      target?.focus({ preventScroll: true });
    }
    return () => {
      if (
        previous?.isConnected &&
        (panel?.contains(document.activeElement) ||
          document.activeElement === document.body)
      )
        previous.focus({ preventScroll: true });
    };
  }, [isOpen]);
  useEffect(() => {
    if (!isOpen) return;
    function keyDown(event) {
      if (!isMobile && !dialogRef.current?.contains(event.target)) return;
      if (event.key === "Escape") {
        if (event.target.matches?.(".ai-source-filter") && event.target.value) return;
        event.preventDefault();
        event.stopPropagation();
        if (view !== "chat") returnToChat();
        else onClose();
      }
    }
    document.addEventListener("keydown", keyDown, true);
    return () => document.removeEventListener("keydown", keyDown, true);
  }, [isOpen, view, onClose, isMobile]);

  return (
    <div
      className="ai-chat-dock"
      inert={isOpen ? undefined : ""}
      onTransitionEnd={(event) => {
        if (isOpen || event.target !== event.currentTarget || event.propertyName !== "transform") return;
        previousActionRef.current = null;
        setView("chat");
        setDeleteTarget(null);
        setSavedNote("");
      }}
    >
      {isMobile && <MobilePanelGradient />}
      <aside
        id="ai-chat-panel"
        className="ai-chat-dialog"
        ref={dialogRef}
        tabIndex={-1}
        aria-label={view === "chat" ? "AI chat" : undefined}
        aria-labelledby={view !== "chat" ? "ai-chat-title" : undefined}
      >
        <header className="ai-chat-header" onMouseDown={onWindowDrag}>
          {view === "chat" && <IconButton icon="back" label="Back to notes" onClick={onClose} />}
          {view !== "chat" && (
            <>
              <IconButton icon="back" label="Back to chat" onClick={returnToChat} />
              <h1 id="ai-chat-title" ref={headingRef} tabIndex={-1}>
                {view === "memory" ? "Workspace memory" : view === "history" ? "Conversations" : view === "connection" ? "Connection & search" : "Save to note"}
              </h1>
            </>
          )}
          {view === "chat" && (
            <nav className="ai-chat-toolbar" aria-label="Chat controls">
              {!newThread && <IconButton icon="plus" label="New chat" disabled={busy} onClick={() => newChat(false)} />}
              {!isPrivate && <IconButton icon="history" label="Chat history" onClick={() => openView("history")} />}
              {!isPrivate && <IconButton icon="memory" label="Workspace memory" disabled={busy} onClick={() => openView("memory")} />}
              {canSplit && <IconButton icon="split" label="Show note beside chat" aria-pressed={split} onClick={onToggleSplit} />}
              {!needsSetup && (
                <IconButton icon="key" label="Manage API key and search" onClick={() => openView("connection")} />
              )}
            </nav>
          )}
        </header>

        {view === "chat" && !newThread && (previewSummary || truncated || isPrivate) && (
          <details className="ai-reference">
            <summary>
              {[
                (previewSummary || truncated) && (sending ? "Previous search" : "Latest search"),
                isPrivate && "Temporary chat",
              ].filter(Boolean).join(" · ")}
            </summary>
            {isPrivate && <p>{temporaryNotice}</p>}
            {previewSummary && <p>{previewSummary}</p>}
            {truncated && <p>Some notes were excerpted or indexing was incomplete.</p>}
          </details>
        )}
        {needsSetup || view === "connection" ? (
          keyLoading ? (
            <div className="ai-connection" role="status">Loading saved API key…</div>
          ) : (
            <KeySetup
              root={workspaceRoot.replaceAll("\\", "/")}
              apiKey={apiKey}
              disabled={sending}
              isMobile={isMobile}
              models={models}
              modelError={modelError}
              onRefreshModels={onRefreshModels}
              loadError={keyError}
              onSave={onApiKeyChange}
              onDone={returnToChat}
            />
          )
        ) : view === "memory" && !isPrivate ? (
          <AiMemory key={workspaceRoot} root={workspaceRoot.replaceAll("\\", "/")} />
        ) : view === "history" ? (
          <div className="ai-history">
            {historyState === "loading" && <p role="status">Loading conversations…</p>}
            {historyState === "error" && (
              <p role="alert">Could not load conversations.{" "}
                <button type="button" className="ai-text-button" onClick={onRefreshHistory}>Try again</button>
              </p>
            )}
            {error && <p role="alert" className="ai-error">{error}</p>}
            {deleteTarget && (
              <div className="ai-delete-confirm">
                <p>Delete “{deleteTarget.title || "Untitled chat"}”? Memories from this chat will also be deleted. Workspace notes are kept.</p>
                <button type="button" className="ai-text-button" onClick={() => setDeleteTarget(null)}>Cancel</button>{" "}
                <button type="button" className="ai-text-button ai-error" disabled={busy} onClick={() => {
                  onDeleteSession(deleteTarget.session_id);
                  setDeleteTarget(null);
                }}>Delete chat</button>
              </div>
            )}
            {historyState === "ready" && !sessions.length && (
              <div className="ai-view-empty">
                <p>No saved conversations yet.</p>
              </div>
            )}
            {sessions.map((session) => (
              <div
                key={session.session_id}
                className={`ai-session${session.session_id === activeSessionId ? " ai-session--active" : ""}`}
              >
                <button
                  className="ai-session-main"
                  type="button"
                  disabled={busy}
                  aria-current={session.session_id === activeSessionId ? "true" : undefined}
                  onClick={() => {
                    onSelectSession(session.session_id);
                    returnToChat();
                  }}
                >
                  <span>{session.title || "Untitled chat"}</span>
                  <small>{[sessionDate(session.updated_at), session.preview_summary].filter(Boolean).join(" · ")}</small>
                  {session.last_question && <small>{session.last_question}</small>}
                </button>
                <details className="ai-menu">
                  <summary aria-label="Conversation actions"><Icon name="more" /></summary>
                  <div className="ai-menu-content">
                    <button type="button" className="ai-text-button" disabled={busy} onClick={(event) => {
                      event.currentTarget.closest("details").open = false;
                      setDeleteTarget(session);
                    }}>Delete chat</button>
                  </div>
                </details>
              </div>
            ))}
          </div>
        ) : view === "save" ? (
          <form className="ai-save-form" onSubmit={saveNote}>
            <label htmlFor="ai-note-title">Note title</label>
            <input
              id="ai-note-title"
              value={saveTitle}
              aria-invalid={invalidNoteName.test(saveTitle)}
              aria-describedby={invalidNoteName.test(saveTitle) ? "ai-note-title-error" : undefined}
              disabled={savingNote}
              onChange={(event) => setSaveTitle(event.target.value)}
            />
            {invalidNoteName.test(saveTitle) && <p id="ai-note-title-error" className="ai-error">Use a title without slashes or filename punctuation.</p>}
            <label htmlFor="ai-note-parent">Save under</label>
            <select
              id="ai-note-parent"
              value={saveParent}
              disabled={savingNote}
              onChange={(event) => setSaveParent(event.target.value)}
            >
              <option value="">Top level</option>
              {savePages.map((page) => (
                <option key={page.page_id} value={page.page_id}>
                  {page.page_id.replace(/^pages:/, "").replaceAll("/", " / ")}
                </option>
              ))}
            </select>
            <div className="ai-save-preview">
              <ReactMarkdown remarkPlugins={markdownPlugins} components={markdownComponents}>
                {saveContent}
              </ReactMarkdown>
            </div>
            {saveError && (
              <p className="ai-error" role="alert">
                {saveError}
              </p>
            )}
            <button
              className="ai-solid-button"
              type="submit"
              disabled={
                savingNote ||
                !saveTitle.trim() ||
                invalidNoteName.test(saveTitle)
              }
            >
              {savingNote ? "Saving..." : "Save note"}
            </button>
          </form>
        ) : (
          <>
            {newThread && apiKey && (
              <div className="ai-chat-start">
                <p>What would you like to ask about?</p>
                <small>Searches Pages and Streams when needed. Diary is excluded.</small>
                {!isPrivate && <button type="button" className="ai-text-button" onClick={() => openView("connection")}>Search settings</button>}
              </div>
            )}
            {!newThread && (
              <div
                className="ai-transcript"
                ref={transcriptRef}
                aria-label="Conversation"
                aria-busy={busy}
                onScroll={() => {
                  const el = transcriptRef.current;
                  followRef.current =
                    el.scrollHeight - el.scrollTop - el.clientHeight < 64;
                  setShowLatest(!followRef.current);
                }}
              >
                {messages.map((message, index) => (
                  <ChatMessage
                    key={`${activeSessionId}-${message.role}-${index}`}
                    message={message}
                    pendingLabel={index === messages.length - 1 ? pendingLabel : ""}
                    streaming={
                      sending &&
                      index === messages.length - 1 &&
                      message.role === "assistant"
                    }
                    onSave={previewSave}
                    onOpenSource={onOpenSource}
                  />
                ))}
                {error && canRetry && (
                  <div className="ai-turn-error" role="alert">
                    <p>Could not complete this response.</p>
                    <button type="button" className="ai-text-button" disabled={busy || !model} onClick={onRetry}>Try again</button>
                    <details><summary>Details</summary><p>{error}</p></details>
                  </div>
                )}
              </div>
            )}
            {!newThread && showLatest && (
              <button
                className="ai-latest"
                type="button"
                onClick={jumpToLatest}
              >
                &darr; Latest
              </button>
            )}
            <div className="ai-status" role="status" aria-live="polite">
              <span className="ai-sr-only">
                {loadingSession
                  ? "Preparing context"
                  : sending
                    ? stopping
                      ? "Stopping response"
                      : pendingLabel || "Generating response"
                    : responseStatus}
              </span>
            </div>
            {searchNotice && <div className="ai-feedback" role="status">{searchNotice}</div>}
            {savedNote && (
              <div className="ai-feedback">
                <span role="status">Note saved</span>
                <button className="ai-text-button" type="button" onClick={() => onOpenNote(savedNote)}>Open note</button>
                <IconButton icon="close" label="Dismiss save confirmation" onClick={() => setSavedNote("")} />
              </div>
            )}
            {error && !canRetry && <p className="ai-feedback ai-error" role="alert">{error}</p>}
            {responseStatus && !error && <p className="ai-feedback" role="status">{responseStatus}</p>}
            {apiKey ? (
              <div className="ai-compose-area">
                <form
                  className="ai-composer"
                  onSubmit={(event) => {
                    followRef.current = true;
                    onSubmit(event);
                  }}
                >
                  {newThread && isPrivate && (
                    <p className="ai-temporary-info">{temporaryNotice}</p>
                  )}
                  {webSearch && <p className="ai-temporary-info" role="status">{webNotice}</p>}
                  <textarea
                    className="ai-input"
                    ref={textareaRef}
                    rows={newThread ? 2 : 1}
                    value={draft}
                    aria-label="Message AI"
                    placeholder={
                      sending
                        ? "Draft your next question..."
                        : newThread
                          ? "Write your first message..."
                          : "Message..."
                    }
                    disabled={loadingSession}
                    onChange={(event) => onDraftChange(event.target.value)}
                    onKeyDown={(event) => {
                      if (
                        event.key === "Enter" &&
                        !event.shiftKey &&
                        !event.nativeEvent.isComposing &&
                        !isMobile
                      ) {
                        event.preventDefault();
                        if (!sending) {
                          followRef.current = true;
                          onSubmit(event);
                        }
                      }
                    }}
                  />
                  {modelError && (
                    <div className="ai-model-status">
                      <span role="status">Could not refresh models.</span>
                      <button className="ai-text-button" type="button" onClick={onRefreshModels}>Retry</button>
                    </div>
                  )}
                  <div className="ai-composer-controls">
                    <div className="ai-composer-options">
                      <select
                        className="ai-model-select"
                        aria-label="AI model"
                        value={model}
                        disabled={sending || !model}
                        onChange={(event) => onModelChange(event.target.value)}
                      >
                        {!model && (
                          <option value="">{models ? "No compatible models" : "Loading models…"}</option>
                        )}
                        {models?.map((id) => (
                          <option key={id} value={id}>
                            {id.replace(/^gpt-([\d.]+)-([a-z])/, (_, version, initial) => `GPT-${version} ${initial.toUpperCase()}`)}
                          </option>
                        ))}
                      </select>
                      <button
                        className="ai-option-toggle ai-web-toggle"
                        type="button"
                        aria-label="Web search for this message"
                        aria-pressed={webSearch}
                        disabled={busy}
                        title="Web search for this message"
                        onClick={onToggleWeb}
                      >
                        <Icon name="web" />
                        <span>Web</span>
                      </button>
                      {newThread && (
                        <button
                          className="ai-option-toggle"
                          type="button"
                          disabled={busy}
                          aria-pressed={isPrivate}
                          title={temporaryNotice}
                          onClick={() => newChat(!isPrivate, true)}
                        >
                          <Icon name="lock" />
                          Temporary
                        </button>
                      )}
                    </div>
                    {sending ? (
                      <button
                        className="ai-send"
                        type="button"
                        aria-label={
                          stopping ? "Stopping response" : "Stop response"
                        }
                        disabled={stopping || !requestReady}
                        onClick={(event) => {
                          event.preventDefault();
                          onStop();
                        }}
                      >
                        <Icon name="stop" />
                        Stop
                      </button>
                    ) : (
                      <button
                        className="ai-send"
                        type="submit"
                        aria-label="Send message"
                        disabled={loadingSession || !model || !draft.trim()}
                      >
                        <Icon name="send" />
                          <span>Send</span>
                      </button>
                    )}
                  </div>
                </form>
              </div>
            ) : (
              <button
                className="ai-connect-prompt"
                type="button"
                onClick={() => openView("connection")}
              >
                Add an API key to reply
              </button>
            )}
          </>
        )}
      </aside>
    </div>
  );
}
