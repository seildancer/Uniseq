import { useContext, useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { cleanEditorMarkdownForPersistence } from "../utils/stripBreak";
import { toStoredMarkdown } from "../utils/imageMarkdown";
import { WorkspaceContext } from "../WorkspaceContext.js";
import { applyExternalEditorText } from "./applyExternalEditorText";
import { canEditSyncFile, isSyncFileLocked } from "../utils/syncFileLock";

const WRITE_DEBOUNCE_MS = 300;

export function useEditorPersistence({
  get,
  pageId,
  text,
  revision,
  isFocused,
  flushRef,
  onMarkdownUpdatedRef,
  onConflict,
  onPersisted,
}) {
  const workspaceRoot = useContext(WorkspaceContext);
  const workspaceRootRef = useRef(workspaceRoot);
  workspaceRootRef.current = workspaceRoot;

  const debounceRef = useRef(null);
  const suppressWriteRef = useRef(false);
  const latestTextRef = useRef(text);
  const revisionRef = useRef(revision);
  const persistedTextRef = useRef(text);
  const initializedRef = useRef(false);
  const persistPromiseRef = useRef(null);
  const isFocusedRef = useRef(isFocused);
  isFocusedRef.current = isFocused;

  useLayoutEffect(() => {
    if (isSyncFileLocked(workspaceRoot, pageId)
      && latestTextRef.current !== persistedTextRef.current
      && latestTextRef.current !== text) return;
    revisionRef.current = revision;
    persistedTextRef.current = text;
  }, [text, revision]);

  function persist(cleanedText, reportConflict) {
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
          if (reportConflict) await onConflict?.(error);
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
        latestTextRef.current = cleanEditorMarkdownForPersistence(toStoredMarkdown(draft));
      }
      while (persistPromiseRef.current) {
        await persistPromiseRef.current;
      }
      const cleaned = latestTextRef.current;
      if (cleaned === persistedTextRef.current) return true;
      return persist(cleaned, !isSyncFileLocked(workspaceRoot, pageId));
    };
  });

  // Reload editor content when an external file change arrives on the same page.
  useLayoutEffect(() => {
    applyExternalEditorText({
      initializedRef,
      getEditor: get,
      nextText: text,
      latestTextRef,
      suppressWriteRef,
      workspaceRoot: workspaceRootRef.current,
      clearPendingWrite: () => clearTimeout(debounceRef.current),
      shouldApply: () => canEditSyncFile(workspaceRoot, pageId)
        ? !isFocusedRef.current
        : persistedTextRef.current === text,
    });
  }, [text, revision]); // eslint-disable-line react-hooks/exhaustive-deps

  onMarkdownUpdatedRef.current = (markdown) => {
    const cleaned = cleanEditorMarkdownForPersistence(toStoredMarkdown(markdown));
    latestTextRef.current = cleaned;
    if (suppressWriteRef.current) return;
    clearTimeout(debounceRef.current);
    debounceRef.current = setTimeout(() => {
      void flushRef.current();
    }, WRITE_DEBOUNCE_MS);
  };
}
