import { useMemo } from "react";
import BlockEditor from "../BlockEditor";
import DiaryPrivacyEditor from "./DiaryPrivacyEditor.jsx";
import { isDiaryStream, readStreamName, selectionForPageId } from "../utils/streamWorkspace.js";

function readPageLabel(page) {
  if (!page) {
    return { title: "", streamName: null };
  }

  const title = page.title || page.page_id;
  const streamName = readStreamName(page.location);
  return { title, streamName };
}

export default function LinkedReferences({
  entries,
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

  if (entries.length === 0) {
    return (
      <section className="linked-refs-panel">
        <div className="linked-refs-heading">
          <h2>Linked references</h2>
          <span className="linked-refs-count">0</span>
        </div>
        <p className="empty-state">Mentions from other pages will appear here.</p>
      </section>
    );
  }

  return (
    <section className="linked-refs-panel">
      <div className="linked-refs-heading">
        <h2>Linked references</h2>
        <span className="linked-refs-count">{entries.length}</span>
      </div>
      <div className="linked-refs-list">
        {groupedEntries.map((group) => {
          const label = readPageLabel(pagesById.get(group.sourcePageId));
          const sourceStream = label.streamName ?? selectionForPageId(group.sourcePageId)?.streamName;
          const isDiarySource = isDiaryStream(sourceStream);

          return (
            <section key={group.sourcePageId} className="linked-refs-source">
              <div className="linked-refs-source-meta">
                <button className="linked-refs-group-title" type="button" onClick={() => onNavigate(group.sourcePageId)}>
                  <span>{label.title || group.sourcePageId}</span>
                  {label.streamName ? (
                    <span className="linked-refs-stream-pill">{label.streamName}</span>
                  ) : null}
                </button>
                <span>{group.entries.length} mention{group.entries.length === 1 ? "" : "s"}</span>
              </div>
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
            </section>
          );
        })}
      </div>
    </section>
  );
}
