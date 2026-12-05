import { useContext, useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { cleanEditorMarkdownForPersistence } from "../utils/stripBreak";
import { toStoredMarkdown } from "../utils/imageMarkdown";
import { WorkspaceContext } from "../WorkspaceContext.js";
import { applyExternalEditorText } from "./applyExternalEditorText";
import { canEditSyncFile, isSyncFileLocked } from "../utils/syncFileLock";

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
  const workspaceRoot = useContext(WorkspaceContext);
  const workspaceRootRef = useRef(workspaceRoot);
  workspaceRootRef.current = workspaceRoot;

  const suppressWriteRef = useRef(false);
  const latestTextRef = useRef(text);
  const handleRef = useRef(blockHandle);
  const persistedTextRef = useRef(text);
  const initializedRef = useRef(false);
  const persistPromiseRef = useRef(null);
  const debounceRef = useRef(null);
  const isFocusedRef = useRef(isFocused);
  isFocusedRef.current = isFocused;

  useLayoutEffect(() => {
    if (isSyncFileLocked(workspaceRoot, blockHandle.source_page_id)
      && latestTextRef.current !== persistedTextRef.current
      && latestTextRef.current !== text) return;
    handleRef.current = blockHandle;
    persistedTextRef.current = text;
  }, [blockHandle, text]);

  function persist(cleanedText, reportConflict) {
    const persistPromise = (async () => {
      try {
        const updated = await invoke("write_block_markdown", {
          handle: handleRef.current,
          replacementMarkdown: cleanedText,
        });
        handleRef.current = updated.handle;
        if (latestTextRef.current === cleanedText) latestTextRef.current = updated.markdown;
        persistedTextRef.current = updated.markdown;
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
      return persist(cleaned, !isSyncFileLocked(workspaceRoot, blockHandle.source_page_id));
    };
  });

  useLayoutEffect(() => {
    applyExternalEditorText({
      initializedRef,
      getEditor: get,
      nextText: text,
      latestTextRef,
      suppressWriteRef,
      workspaceRoot: workspaceRootRef.current,
      clearPendingWrite: () => clearTimeout(debounceRef.current),
      shouldApply: () => canEditSyncFile(workspaceRoot, blockHandle.source_page_id)
        ? !isFocusedRef.current
        : persistedTextRef.current === text,
    });
  }, [text, blockHandle.source_page_revision]); // eslint-disable-line react-hooks/exhaustive-deps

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
