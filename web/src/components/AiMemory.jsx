import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export default function AiMemory({ root }) {
  const [data, setData] = useState(null);
  const [editing, setEditing] = useState(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [changed, setChanged] = useState(false);

  useEffect(() => {
    let active = true;
    const subscription = listen("ai-memory-changed", ({ payload }) => {
      if (active && root === payload) setChanged(true);
    });
    return () => {
      active = false;
      void subscription.then((stop) => stop(), () => {});
    };
  }, [root]);

  useEffect(() => {
    let active = true;
    setError("");
    setBusy(true);
    setChanged(false);
    invoke("workspace_memory", { root })
      .then((result) => { if (active) setData(result); })
      .catch(() => { if (active) setError("Could not load workspace memory."); })
      .finally(() => { if (active) setBusy(false); });
    return () => { active = false; };
  }, [root, revision]);

  async function save() {
    const { previous, text, row, removing } = editing;
    setBusy(true);
    setError("");
    try {
      const result = await invoke("workspace_memory", {
        root,
        edit: {
          previous,
          text: removing ? "" : text,
          session_id: row?.session_id,
          index: row?.memory.index,
          source_hash: row?.memory.source_hash,
        },
      });
      setData(result);
      setEditing(null);
      setChanged(false);
    } catch (problem) {
      setError(problem?.message || "Could not update workspace memory.");
    } finally {
      setBusy(false);
    }
  }

  function controls(row, previous) {
    const begin = (removing) => {
      setError("");
      setEditing({ row, previous, text: previous, removing });
    };
    if (!editing || editing.row !== row) {
      return (
        <div className="ai-memory-actions">
          <button type="button" className="ai-text-button" disabled={busy || !!editing} onClick={() => begin(false)}>
            {previous ? "Edit" : "Add a note"}
          </button>
          {previous && <button type="button" className="ai-text-button" disabled={busy || !!editing} onClick={() => begin(true)}>Forget</button>}
        </div>
      );
    }
    return (
      <form onSubmit={(event) => { event.preventDefault(); void save(); }}>
        {editing.removing ? (
          <p>Forget this memory on synced devices? {row && "The chat and any separate copies will stay in history."}</p>
        ) : (
          <>
            {row && <small>Add [[Project/Topic]] to limit this statement to that page and its descendants. Editing replaces the original page restrictions.</small>}
            <textarea
              autoFocus
              aria-label="Memory text"
              maxLength={row ? 600 : undefined}
              rows={row ? 4 : 7}
              disabled={busy}
              value={editing.text}
              onChange={(event) => setEditing({ ...editing, text: event.target.value })}
            />
          </>
        )}
        <div className="ai-memory-actions">
          <button type="button" className="ai-text-button" disabled={busy} onClick={() => setEditing(null)}>Cancel</button>
          <button type="submit" className={editing.removing ? "ai-text-button ai-error" : "ai-solid-button"}
            disabled={busy || (!editing.removing && !editing.text.trim())}>
            {editing.removing ? "Confirm forget" : "Save"}
          </button>
        </div>
        {error && <p className="ai-error" role="alert">{error}</p>}
      </form>
    );
  }

  function entry(row) {
    const scope = row.scope === null ? "Invalid link · excluded" : row.scope.length
      ? row.scope.join(" + ") : row.memory.kind === "context" ? "Keyword match" : `Response ${row.memory.kind}`;
    return (
      <article key={row.session_id + "/" + row.memory.index}>
        <small>{scope}{row.status === "repeated" ? " · Duplicate" : ""}</small>
        <p>{row.memory.text}</p>
        <details>
          <summary>{row.title} · {new Date(Number(row.memory.recorded_at) * 1000).toLocaleDateString()}{row.memory.edited && " · Edited"}</summary>
          <p>{row.source}</p>
        </details>
        {controls(row, row.memory.text)}
      </article>
    );
  }

  const rows = data?.entries ?? [];
  const conflicts = rows.filter((row) => row.status === "conflict");
  const duplicates = rows.filter((row) => row.status === "repeated");

  return (
    <div className="ai-history ai-memory">
      <p>A direct reply can save one line from your message as a preference or decision. Turns that search notes skip saving new memories. Relevant memories may go to OpenAI. Temporary chats skip memory.</p>
      {(changed || error) && (
        <div className="ai-memory-actions">
          {changed && <span>Memory changed.</span>}
          <button type="button" className="ai-text-button" disabled={busy} onClick={() => {
            setEditing(null);
            setRevision((n) => n + 1);
          }}>{editing ? "Discard draft and reload" : "Reload"}</button>
        </div>
      )}
      {!editing && error && <p className="ai-error" role="alert">{error}</p>}
      {!data && busy && <div role="status">Loading memory…</div>}
      {data && (
        <>
          {!!conflicts.length && (
            <>
              <h2>Preferences to review</h2>
              <small>There are multiple instructions for the same response setting. Chats skip this setting until you edit or forget the competing instructions.</small>
              {conflicts.map(entry)}
            </>
          )}
          <h2>From conversations</h2>
          <small>Each question can use up to four response preferences, four page matches and four keyword matches. Decisions stay with their source chat until you edit or forget them or delete the chat.</small>
          {!rows.length && <p>No saved statements yet.</p>}
          {rows.filter((row) => row.status === "active").map(entry)}
          {!!duplicates.length && (
            <details>
              <summary>Duplicate statements ({duplicates.length})</summary>
              <small>Chats use one copy. To forget a statement everywhere, remove all copies.</small>
              {duplicates.map(entry)}
            </details>
          )}
          <h2>Pinned workspace note</h2>
          <small>Regular chats always include the first 6,000 characters of this note. Edit it here or in uniseq/ai/memory.md. AI never changes this note.</small>
          {data.manual && <p>{data.manual}</p>}
          {controls(null, data.manual)}
        </>
      )}
    </div>
  );
}
