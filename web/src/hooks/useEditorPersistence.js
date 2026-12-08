import { useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { applyExternalEditorText } from "./applyExternalEditorText";

const WRITE_DEBOUNCE_MS = 300;

export function useEditorPersistence({
  get,
  pageId,
  text,
  revision,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
  onPersisted,
}) {
  const debounceRef = useRef(null);
  const latestTextRef = useRef(text);
  const revisionRef = useRef(revision);
  const persistedTextRef = useRef(text);
  const initializedRef = useRef(false);
  const persistPromiseRef = useRef(null);

  useLayoutEffect(() => {
    if (latestTextRef.current !== persistedTextRef.current && latestTextRef.current !== text) return;
    revisionRef.current = revision;
    persistedTextRef.current = text;
    applyExternalEditorText({
      initializedRef,
      getEditor: get,
      nextText: text,
      latestTextRef,
      clearPendingWrite: () => clearTimeout(debounceRef.current),
    });
  }, [text, revision]);

  function persist(cleanedText) {
    const persistPromise = (async () => {
      try {
        const updated = await invoke("write_page_content", {
          pageId,
          text: cleanedText,
          expectedRevision: revisionRef.current,
        });
        persistedTextRef.current = updated.text;
        revisionRef.current = updated.revision;
        const shouldApplyPersistedText = latestTextRef.current === cleanedText;
        if (shouldApplyPersistedText) {
          latestTextRef.current = updated.text;
        }
        onPersisted?.(updated, { applyText: shouldApplyPersistedText });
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
