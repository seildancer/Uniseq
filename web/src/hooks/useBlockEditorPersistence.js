import { useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { applyExternalEditorText } from "./applyExternalEditorText";

const WRITE_DEBOUNCE_MS = 300;

export function useBlockEditorPersistence({
  get,
  blockHandle,
  text,
  isFocused,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
}) {
  const latestTextRef = useRef(text);
  const handleRef = useRef(blockHandle);
  const persistedTextRef = useRef(text);
  const initializedRef = useRef(false);
  const persistPromiseRef = useRef(null);
  const debounceRef = useRef(null);
  const isFocusedRef = useRef(isFocused);
  isFocusedRef.current = isFocused;

  useLayoutEffect(() => {
    if (latestTextRef.current !== persistedTextRef.current && latestTextRef.current !== text) return;
    const currentRevision = handleRef.current.source_page_revision;
    const incomingRevision = blockHandle.source_page_revision;
    if (isFocusedRef.current && currentRevision.content_hash === incomingRevision.content_hash
      && currentRevision.len_bytes === incomingRevision.len_bytes && persistedTextRef.current !== text) return;
    handleRef.current = blockHandle;
    persistedTextRef.current = text;
    applyExternalEditorText({
      initializedRef,
      getEditor: get,
      nextText: text,
      latestTextRef,
      clearPendingWrite: () => clearTimeout(debounceRef.current),
    });
  }, [blockHandle, text]);

  function persist(cleanedText) {
    const persistPromise = (async () => {
      try {
        handleRef.current = await invoke("write_block_markdown", {
          handle: handleRef.current,
          replacementMarkdown: cleanedText,
        });
        persistedTextRef.current = cleanedText;
        return true;
      } catch (error) {
        if (error?.code === "structural_conflict") {
          await onConflict?.(error);
          return false;
        }
        console.error(error);
        return false;
      } finally {
        persistPromiseRef.current = null;
      }
    })();

    persistPromiseRef.current = persistPromise;
    return persistPromise;
  }

  useLayoutEffect(() => {
    flushRef.current = async (draft) => {
      clearTimeout(debounceRef.current);
      if (draft !== undefined) {
        latestTextRef.current = draft;
      }
      while (persistPromiseRef.current) {
        await persistPromiseRef.current;
      }
      const cleaned = latestTextRef.current;
      if (cleaned === persistedTextRef.current) return true;
      return persist(cleaned);
    };
  });

  onMarkdownUpdatedRef.current = (markdown) => {
    latestTextRef.current = markdown;
    clearTimeout(debounceRef.current);
    debounceRef.current = setTimeout(() => {
      void flushRef.current();
    }, WRITE_DEBOUNCE_MS);
  };
}
