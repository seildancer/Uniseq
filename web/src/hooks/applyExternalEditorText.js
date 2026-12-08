export function applyExternalEditorText({
  initializedRef,
  getEditor,
  nextText,
  latestTextRef,
  clearPendingWrite,
  shouldApply,
}) {
  if (!initializedRef.current) {
    initializedRef.current = true;
    return;
  }

  const editor = getEditor();
  if (!editor || nextText === latestTextRef.current || shouldApply?.() === false) return;

  latestTextRef.current = nextText;
  editor.replaceExternalText(nextText);
  clearPendingWrite?.();
}
