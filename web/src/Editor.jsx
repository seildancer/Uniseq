import CodeMirrorMarkdownEditor from "./components/CodeMirrorMarkdownEditor";
import { useMarkdownEditorBridge } from "./hooks/useMarkdownEditorBridge";
import { useEditorPersistence } from "./hooks/useEditorPersistence";

function PageEditorInner({
  pageId,
  text,
  revision,
  pages,
  onNavigate,
  flushRef,
  onConflict,
  onPersisted,
  onStaleSnapshot,
  focusEditorRef,
  onFocusChange,
}) {
  const { onMarkdownUpdatedRef, editorGetRef, getEditor } = useMarkdownEditorBridge();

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
      documentKey={pageId}
      revision={revision}
      onStaleSnapshot={onStaleSnapshot}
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

export default function PageEditor({
  pageId,
  text,
  revision,
  pages,
  onNavigate,
  onConflict,
  onPersisted,
  onStaleSnapshot,
  focusEditorRef = null,
  onFocusChange = null,
}) {
  const { flushRef } = useMarkdownEditorBridge();

  return (
    <PageEditorInner
      pageId={pageId}
      text={text}
      revision={revision}
      pages={pages}
      onNavigate={onNavigate}
      flushRef={flushRef}
      onConflict={onConflict}
      onPersisted={onPersisted}
      onStaleSnapshot={onStaleSnapshot}
      focusEditorRef={focusEditorRef}
      onFocusChange={onFocusChange}
    />
  );
}
