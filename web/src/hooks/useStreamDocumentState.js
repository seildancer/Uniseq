import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";

export function useStreamDocumentState({
  streamName,
  dateName,
  existingPageId,
  reloadToken,
  onError,
  onRefresh,
}) {
  const fallbackPageId = `stream:${streamName}/${dateName}`;
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const loadedPageIdRef = useRef(null);
  const loadSeqRef = useRef(0);
  const skipNextExistingPageHydrationRef = useRef(false);
  const [backedPageId, setBackedPageId] = useState(existingPageId ?? fallbackPageId);
  const [backedText, setBackedText] = useState("");
  const [backedRevision, setBackedRevision] = useState(null);
  const [loading, setLoading] = useState(Boolean(existingPageId));
  const clearingRemovedPage = !existingPageId
    && loadedPageIdRef.current === fallbackPageId
    && !skipNextExistingPageHydrationRef.current;
  const shouldSkipFirstExistingPageHydration = (
    skipNextExistingPageHydrationRef.current
    && existingPageId === fallbackPageId
    && loadedPageIdRef.current === existingPageId
  );

  useEffect(() => {
    setBackedPageId(existingPageId ?? fallbackPageId);
    if (!existingPageId) {
      loadedPageIdRef.current = null;
      setBackedText("");
      setBackedRevision(null);
      setLoading(false);
      return;
    }
    if (shouldSkipFirstExistingPageHydration) {
      setLoading(false);
      return;
    }
    if (existingPageId !== loadedPageIdRef.current) {
      setBackedText("");
      setBackedRevision(null);
      setLoading(true);
    }
  }, [existingPageId, fallbackPageId, shouldSkipFirstExistingPageHydration]);

  useEffect(() => {
    const seq = ++loadSeqRef.current;
    if (!existingPageId) {
      setLoading(false);
      return;
    }
    if (shouldSkipFirstExistingPageHydration) {
      skipNextExistingPageHydrationRef.current = false;
      setLoading(false);
      return;
    }

    const isColdLoad = loadedPageIdRef.current !== backedPageId;
    if (isColdLoad) {
      setLoading(true);
    }
    let active = true;
    invoke("page_content", { pageId: backedPageId })
      .then((result) => {
        if (!active || seq !== loadSeqRef.current) return;
        loadedPageIdRef.current = backedPageId;
        setBackedText(result.text);
        setBackedRevision(result.revision);
        setLoading(false);
      })
      .catch((error) => {
        if (!active || seq !== loadSeqRef.current) return;
        setLoading(false);
        if (error?.code === "missing_page") {
          loadedPageIdRef.current = null;
          setBackedPageId(fallbackPageId);
          setBackedText("");
          setBackedRevision(null);
          return;
        }
        onErrorRef.current?.(error);
      });
    return () => { active = false; };
  }, [
    backedPageId,
    existingPageId,
    fallbackPageId,
    reloadToken,
    shouldSkipFirstExistingPageHydration,
  ]);

  async function handleConflictReload() {
    if (!backedPageId) {
      return;
    }

    try {
      const result = await invoke("page_content", { pageId: backedPageId });
      setBackedText(result.text);
      setBackedRevision(result.revision);
    } catch (error) {
      onError?.(error);
    }
  }

  async function handleSyncReload() {
    const seq = ++loadSeqRef.current;
    const snapshot = await invoke("page_content", { pageId: backedPageId }).catch((error) => {
      if (error?.code !== "missing_page") throw error;
      return { text: "", revision: null };
    });
    if (seq !== loadSeqRef.current) return;
    flushSync(() => {
      setBackedText(snapshot.text);
      setBackedRevision(snapshot.revision);
      setLoading(false);
    });
  }

  return {
    backedPageId,
    backedRevision,
    backedText,
    loading: loading || clearingRemovedPage,
    handleConflictReload,
    handleSyncReload,
    handlePersisted: (updated, options) => {
      // Keep the displayed snapshot consistent. A revision-only update can
      // make an undo during this write look saved, losing the pending edit.
      // useEditorPersistence already has the new revision for the next write.
      if (options?.applyText !== false) {
        setBackedText(updated.text);
        setBackedRevision(updated.revision);
      }
      if (!existingPageId && backedPageId === fallbackPageId && !skipNextExistingPageHydrationRef.current) {
        loadedPageIdRef.current = fallbackPageId;
        skipNextExistingPageHydrationRef.current = true;
        void onRefresh?.();
      }
    },
  };
}
