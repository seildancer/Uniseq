import { useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useDebouncedEditorSave } from "./useDebouncedEditorSave.js";

export function useBlockEditorPersistence({
  get,
  blockHandle,
  text,
  isFocused,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
}) {
  const handleRef = useRef(blockHandle);
  const isFocusedRef = useRef(isFocused);
  isFocusedRef.current = isFocused;

  const { latestTextRef, persistedTextRef, acceptExternalText } = useDebouncedEditorSave({
    get,
    text,
    flushRef,
    onMarkdownUpdatedRef,
    onConflict,
    async write(draft) {
      handleRef.current = await invoke("write_block_markdown", {
        handle: handleRef.current,
        replacementMarkdown: draft,
      });
      return { text: draft };
    },
  });

  useLayoutEffect(() => {
    if (latestTextRef.current !== persistedTextRef.current && latestTextRef.current !== text) return;
    const currentRevision = handleRef.current.source_page_revision;
    const incomingRevision = blockHandle.source_page_revision;
    if (isFocusedRef.current && currentRevision.content_hash === incomingRevision.content_hash
      && currentRevision.len_bytes === incomingRevision.len_bytes && persistedTextRef.current !== text) return;
    handleRef.current = blockHandle;
    acceptExternalText(text);
  }, [blockHandle, text]);
}
