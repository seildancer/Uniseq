import { useLayoutEffect, useRef } from "react";
import { applyExternalEditorText } from "./applyExternalEditorText";

const EDITOR_WRITE_DEBOUNCE_MS = 1000;

export function useDebouncedEditorSave({
  get,
  text,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
  write,
  onPersisted,
}) {
  const latestTextRef = useRef(text);
  const persistedTextRef = useRef(text);
  const initializedRef = useRef(false);
  const debounceRef = useRef(null);
  const pendingWriteRef = useRef(null);

  function clearPendingWrite() {
    clearTimeout(debounceRef.current);
  }

  function acceptExternalText(nextText) {
    persistedTextRef.current = nextText;
    applyExternalEditorText({
      initializedRef,
      getEditor: get,
      nextText,
      latestTextRef,
      clearPendingWrite,
    });
  }

  async function persist(draft) {
    try {
      const updated = await write(draft);
      persistedTextRef.current = updated.text;
      const applyText = latestTextRef.current === draft;
      if (applyText) latestTextRef.current = updated.text;
      onPersisted?.(updated, { applyText });
      return true;
    } catch (error) {
      if (error?.code === "structural_conflict") {
        await onConflict?.(error);
        return false;
      }
      console.error(error);
      return false;
    }
  }

  useLayoutEffect(() => {
    flushRef.current = async (draft) => {
      clearPendingWrite();
      if (draft !== undefined) latestTextRef.current = draft;
      while (pendingWriteRef.current) {
        await pendingWriteRef.current;
      }
      const latestText = latestTextRef.current;
      if (latestText === persistedTextRef.current) return true;
      pendingWriteRef.current = persist(latestText);
      try {
        return await pendingWriteRef.current;
      } finally {
        pendingWriteRef.current = null;
      }
    };
  });

  onMarkdownUpdatedRef.current = (markdown) => {
    latestTextRef.current = markdown;
    clearPendingWrite();
    debounceRef.current = setTimeout(() => {
      void flushRef.current();
    }, EDITOR_WRITE_DEBOUNCE_MS);
  };

  return { latestTextRef, persistedTextRef, acceptExternalText };
}
