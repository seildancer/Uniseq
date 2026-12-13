import { useEffect, useRef } from "react";
import CodeMirrorMarkdownEditor from "./CodeMirrorMarkdownEditor";
import { useMarkdownEditorBridge } from "../hooks/useMarkdownEditorBridge";
import { useEditorPersistence } from "../hooks/useEditorPersistence";
import { useStreamDocumentState } from "../hooks/useStreamDocumentState";

function BackedStreamEditor({
  pageId,
  text,
  revision,
  pages,
  onNavigate,
  onConflict,
  onSyncReload,
  onPersisted,
  focusEditorRef,
  onFocusChange,
}) {
  const { flushRef, onMarkdownUpdatedRef, editorGetRef, getEditor } = useMarkdownEditorBridge();

  useEditorPersistence({
    get: getEditor,
    text,
    revision,
    pageId,
    flushRef,
    onMarkdownUpdatedRef,
    onConflict,
    onPersisted,
  });

  return (
    <CodeMirrorMarkdownEditor
      showCards
      documentKey={pageId}
      revision={revision}
      onSyncReload={onSyncReload}
      text={text}
      pages={pages}
      onNavigate={onNavigate}
      flushRef={flushRef}
      onMarkdownUpdatedRef={onMarkdownUpdatedRef}
      editorGetRef={editorGetRef}
      focusEditorRef={focusEditorRef}
      onFocusChange={onFocusChange}
    />
  );
}

export default function StreamSingleEditor({
  streamName,
  dateName,
  existingPageId,
  pages,
  reloadToken,
  onNavigate,
  onError,
  onRefresh,
  focusEditorRef,
  onFocusChange,
  onReadyChange,
}) {
  const {
    backedPageId,
    backedRevision,
    backedText,
    loading,
    handleConflictReload,
    handleSyncReload,
    handlePersisted,
  } = useStreamDocumentState({
    streamName,
    dateName,
    existingPageId,
    reloadToken,
    onError,
    onRefresh,
  });

  const onReadyChangeRef = useRef(onReadyChange);
  useEffect(() => {
    onReadyChangeRef.current = onReadyChange;
  }, [onReadyChange]);

  useEffect(() => {
    // The same editor can stay mounted across date and column changes.
    if (loading) return;
    onReadyChangeRef.current?.(true);
    return () => onReadyChangeRef.current?.(false);
  }, [loading]);

  const createdRefreshSentRef = useRef(Boolean(existingPageId));
  useEffect(() => {
    createdRefreshSentRef.current = Boolean(existingPageId);
  }, [existingPageId, streamName, dateName]);

  if (loading) {
    return null;
  }

  return (
    <BackedStreamEditor
      key={backedPageId}
      pageId={backedPageId}
      text={backedText}
      revision={backedRevision}
      pages={pages}
      onNavigate={onNavigate}
      onConflict={handleConflictReload}
      onSyncReload={handleSyncReload}
      onPersisted={() => {
        if (createdRefreshSentRef.current) {
          return;
        }
        createdRefreshSentRef.current = true;
        handlePersisted();
      }}
      focusEditorRef={focusEditorRef}
      onFocusChange={onFocusChange}
    />
  );
}
