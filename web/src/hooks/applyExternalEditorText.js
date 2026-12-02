import { replaceAll } from "@milkdown/utils";
import { editorViewCtx } from "@milkdown/core";
import { toEditorMarkdown } from "../utils/imageMarkdown";

const externalDocuments = new WeakSet();

export function isExternalEditorDocument(doc) {
  return externalDocuments.has(doc);
}

export function applyExternalEditorText({
  initializedRef,
  getEditor,
  nextText,
  latestTextRef,
  suppressWriteRef,
  workspaceRoot,
  clearPendingWrite,
  shouldApply,
}) {
  if (!initializedRef.current) {
    initializedRef.current = true;
    return;
  }

  const editor = getEditor();
  if (!editor || nextText === latestTextRef.current || shouldApply?.() === false) {
    return;
  }

  suppressWriteRef.current = true;
  latestTextRef.current = nextText;
  editor.action(replaceAll(toEditorMarkdown(nextText, workspaceRoot)));
  editor.action((ctx) => externalDocuments.add(ctx.get(editorViewCtx).state.doc));
  clearPendingWrite?.();
  setTimeout(() => {
    suppressWriteRef.current = false;
  }, 0);
}
