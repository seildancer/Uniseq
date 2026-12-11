import { useId, useMemo, useState } from "react";
import { formatDateLabel } from "../utils/streamDates.js";
import BlockEditor from "../BlockEditor";
import DiaryPrivacyEditor from "./DiaryPrivacyEditor.jsx";
import { isDiaryStream, readStreamName, selectionForPageId } from "../utils/streamWorkspace.js";

function ReferenceSource({ title, stream, count, onOpen, children }) {
  const [expanded, setExpanded] = useState(true);
  const id = useId();
  const name = stream ? `${title} · ${stream}` : title;
  return (
    <section className="linked-refs-source">
      <div className="linked-refs-source-meta">
        <h3>
          <button className="linked-refs-group-title" type="button" onClick={onOpen} aria-label={`Open ${name}`}>
            <span>{title}</span>
            {stream && <span className="linked-refs-stream-label">{stream}</span>}
          </button>
        </h3>
        <button
          type="button"
          className="linked-refs-toggle"
          aria-expanded={expanded}
          aria-controls={id}
          aria-label={`${count} ${count === 1 ? "mention" : "mentions"} from ${name}`}
          onClick={() => setExpanded(!expanded)}
        >
          {count} {count === 1 ? "mention" : "mentions"}
          <svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true">
            <path d="m4 6 4 4 4-4" />
          </svg>
        </button>
      </div>
      <div id={id} className="linked-refs-mentions" hidden={!expanded}>{children}</div>
    </section>
  );
}

export default function LinkedReferences({
  entries,
  loading,
  failed,
  pages,
  onNavigate,
  onReload,
  onNotice,
  diaryPrivacy,
}) {
  const pagesById = useMemo(() => new Map(pages.map((page) => [page.page_id, page])), [pages]);

  const sourcePageSortTitle = (sourcePageId) => {
    const page = pagesById.get(sourcePageId);
    return page?.title || page?.page_id || sourcePageId;
  };
  const groupedEntries = useMemo(() => {
    const groups = [];
    const bySource = new Map();
    for (const entry of entries) {
      const existing = bySource.get(entry.source_page_id);
      if (existing) {
        existing.entries.push(entry);
        continue;
      }
      const group = { sourcePageId: entry.source_page_id, entries: [entry] };
      bySource.set(entry.source_page_id, group);
      groups.push(group);
    }
    return groups.sort((left, right) =>
      sourcePageSortTitle(right.sourcePageId).localeCompare(sourcePageSortTitle(left.sourcePageId))
    );
  }, [entries, pagesById]);

  return (
    <section className="linked-refs-panel" aria-busy={loading}>
      <div className="linked-refs-heading">
        <h2>Linked references</h2>
        {loading && (
          <span className="linked-refs-loading" role="status" aria-label="Loading linked references">
            <span /><span /><span />
          </span>
        )}
        <span className="linked-refs-count" hidden={loading || failed}>
          {entries.length} {entries.length === 1 ? "mention" : "mentions"}
          {entries.length > 0 && ` · ${groupedEntries.length} ${groupedEntries.length === 1 ? "source" : "sources"}`}
        </span>
      </div>
      <div className="linked-refs-list">
        {failed ? (
          <p className="linked-refs-empty">Couldn’t load linked references.</p>
        ) : !loading && entries.length === 0 && (
          <p className="linked-refs-empty">Mentions will appear here when you link to this page from another note.</p>
        )}
        {groupedEntries.map((group) => {
          const page = pagesById.get(group.sourcePageId);
          const sourceStream = readStreamName(page?.location) ?? selectionForPageId(group.sourcePageId)?.streamName;
          const title = page?.title || group.sourcePageId;
          const isDiarySource = isDiaryStream(sourceStream);

          return (
            <ReferenceSource
              key={group.sourcePageId}
              title={sourceStream && /^\d{4}_\d{2}_\d{2}$/.test(title) ? formatDateLabel(title) : title}
              stream={sourceStream}
              count={group.entries.length}
              onOpen={() => onNavigate(group.sourcePageId)}
            >
              {group.entries.map((entry, entryIndex) => {
                const refKey = `${entry.source_page_id}:${entryIndex}`;
                return (
                  <DiaryPrivacyEditor
                    className="linked-ref-row"
                    key={refKey}
                    privacy={diaryPrivacy}
                    isDiary={isDiarySource}
                  >
                    <BlockEditor
                      editorKey={refKey}
                      entry={entry}
                      pages={pages}
                      onNavigate={onNavigate}
                      onReload={onReload}
                      onNotice={onNotice}
                    />
                  </DiaryPrivacyEditor>
                );
              })}
            </ReferenceSource>
          );
        })}
      </div>
    </section>
  );
}
