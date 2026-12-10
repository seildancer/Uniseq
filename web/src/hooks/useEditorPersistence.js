import { useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useDebouncedEditorSave } from "./useDebouncedEditorSave.js";

export function useEditorPersistence({
  get,
  pageId,
  text,
  revision,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
  onPersisted,
  write = (draft, expectedRevision) => invoke("write_page_content", {
    pageId,
    text: draft,
    expectedRevision,
  }),
}) {
  const revisionRef = useRef(revision);
  const { latestTextRef, persistedTextRef, acceptExternalText } = useDebouncedEditorSave({
    get,
    text,
    flushRef,
    onMarkdownUpdatedRef,
    onConflict,
    write: (draft) => write(draft, revisionRef.current),
    onPersisted(updated, options) {
      revisionRef.current = updated.revision;
      onPersisted?.(updated, options);
    },
  });

  useLayoutEffect(() => {
    if (latestTextRef.current !== persistedTextRef.current && latestTextRef.current !== text) return;
    revisionRef.current = revision;
    acceptExternalText(text);
  }, [text, revision]);
}
