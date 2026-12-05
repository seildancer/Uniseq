import { useContext, useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { Editor, rootCtx, defaultValueCtx, editorViewCtx, editorViewOptionsCtx, prosePluginsCtx, remarkPluginsCtx, remarkStringifyOptionsCtx, serializerCtx } from "@milkdown/core";
import { commonmark } from "@milkdown/preset-commonmark";
import { gfm } from "@milkdown/preset-gfm";
import { history } from "@milkdown/plugin-history";
import { listener, listenerCtx } from "@milkdown/plugin-listener";
import { Milkdown, MilkdownProvider, useEditor } from "@milkdown/react";
import { TextSelection } from "prosemirror-state";
import breaks from "remark-breaks";

import createBackspacePlugin from "../plugins/backspacePlugin";
import createDeleteKeyPlugin from "../plugins/deleteKeyPlugin";
import createIndentPlugin from "../plugins/indentPlugin";
import createWikilinkPlugin, { resetWikilinkFocus } from "../plugins/wikilinkPlugin";
import blockHighlightPlugin, { resetBlockHighlightFocus } from "../plugins/blockHighlightPlugin";
import imageResizePlugin from "../plugins/imageResizePlugin";
import taskListClickPlugin from "../plugins/taskListClickPlugin";
import AutocompleteEditor from "./Autocomplete";
import { WorkspaceContext } from "../WorkspaceContext.js";
import { toEditorMarkdown } from "../utils/imageMarkdown.js";
import { useSyncEditorPersistence } from "../hooks/useSyncEditorPersistence";
import { canEditSyncFile, isSyncFileLocked, subscribeToSyncFileLocks } from "../utils/syncFileLock";
import { isExternalEditorDocument } from "../hooks/applyExternalEditorText";

function MilkdownMarkdownEditorInner({
  documentKey,
  syncPageId,
  editorInput,
  text,
  pages,
  onNavigate,
  onMarkdownUpdatedRef,
  className,
  editorGetRef,
  focusEditorRef,
  onFocusChange,
}) {
  const workspaceRoot = useContext(WorkspaceContext);
  const editable = () => canEditSyncFile(workspaceRoot, syncPageId);
  const editableRef = useRef(editable);
  editableRef.current = editable;
  const isLocked = useSyncExternalStore(
    subscribeToSyncFileLocks,
    () => isSyncFileLocked(workspaceRoot, syncPageId),
  );
  const reportedDocument = useRef(null);
  const navigateRef = useRef(onNavigate);
  const pagesRef = useRef(pages);
  navigateRef.current = onNavigate;
  pagesRef.current = pages;

  useEffect(() => {
    resetWikilinkFocus();
    resetBlockHighlightFocus();
  }, [documentKey]);

  function takeDraft(ctx, doc) {
    if (reportedDocument.current === doc) return;
    reportedDocument.current = doc;
    if (!isExternalEditorDocument(doc)) {
      return ctx.get(serializerCtx)(doc);
    }
  }

  const { get } = useEditor((root) =>
    Editor.make()
      .config((ctx) => {
        ctx.set(rootCtx, root);
        ctx.set(defaultValueCtx, toEditorMarkdown(text, workspaceRoot));
        ctx.update(remarkStringifyOptionsCtx, (opts) => ({ ...opts, bullet: "-" }));
        ctx.update(editorViewOptionsCtx, (opts) => ({
          ...opts,
          editable: () => editableRef.current(),
          attributes: { spellcheck: "false" },
        }));

        ctx.update(remarkPluginsCtx, (plugins) => [...plugins, breaks]);
        ctx.update(prosePluginsCtx, (plugins) => [
          createBackspacePlugin(),
          createDeleteKeyPlugin(),
          createIndentPlugin(),
          taskListClickPlugin(),
          ...plugins,
          createWikilinkPlugin(navigateRef, pagesRef),
        ]);
        ctx.get(listenerCtx)
          .mounted((ctx) => { reportedDocument.current = ctx.get(editorViewCtx).state.doc; })
          .updated((ctx, doc) => {
            const draft = takeDraft(ctx, doc);
            if (draft !== undefined) onMarkdownUpdatedRef.current?.(draft);
          });
      })
      .use(commonmark)
      .use(gfm)
      .use(listener)
      .use(history)
      .use(blockHighlightPlugin)
      .use(imageResizePlugin)
  );

  editorInput.current = {
    isComposing: () => get()?.action((ctx) => ctx.get(editorViewCtx).composing),
    capture: () => get()?.action((ctx) => takeDraft(ctx, ctx.get(editorViewCtx).state.doc)),
  };

  if (editorGetRef) {
    editorGetRef.current = get;
  }

  useLayoutEffect(() => subscribeToSyncFileLocks(() => {
    const editor = get();
    if (editor) {
      editor.action((ctx) => ctx.get(editorViewCtx).setProps({ editable: editableRef.current }));
    }
  }), [get]);

  useEffect(() => {
    if (!focusEditorRef) {
      return undefined;
    }

    const focusEditor = ({ atEnd = true, point = null } = {}) => {
      const editor = get();
      if (!editor) {
        return false;
      }

      const view = editor.action((ctx) => ctx.get(editorViewCtx));
      if (point) {
        const rect = view.dom.getBoundingClientRect();
        const left = rect.left + (rect.width * point.xRatio);
        const top = rect.top + (rect.height * point.yRatio);
        const target = view.posAtCoords({ left, top });
        if (target?.pos != null) {
          view.dispatch(
            view.state.tr
              .setSelection(TextSelection.create(view.state.doc, target.pos))
              .scrollIntoView(),
          );
        } else if (atEnd) {
          view.dispatch(
            view.state.tr
              .setSelection(TextSelection.atEnd(view.state.doc))
              .scrollIntoView(),
          );
        }
      } else if (atEnd) {
        view.dispatch(
          view.state.tr
            .setSelection(TextSelection.atEnd(view.state.doc))
            .scrollIntoView(),
        );
      }
      view.focus();
      return true;
    };

    focusEditorRef.current = focusEditor;
    return () => {
      if (focusEditorRef.current === focusEditor) {
        focusEditorRef.current = null;
      }
    };
  }, [focusEditorRef, get]);

  return (
    <AutocompleteEditor get={get} pages={pages} className={className} onFocusChange={onFocusChange}>
      {isLocked ? <span className="sync-editor-status" role="status">Syncing · Read-only</span> : null}
      <Milkdown />
    </AutocompleteEditor>
  );
}

export default function MilkdownMarkdownEditor({
  documentKey,
  syncPageId = documentKey,
  revision,
  onSyncReload,
  onStaleSnapshot,
  text,
  pages,
  onNavigate,
  flushRef,
  onMarkdownUpdatedRef,
  className = "milkdown-editor",
  editorGetRef = null,
  focusEditorRef = null,
  onFocusChange = null,
}) {
  const workspaceRoot = useContext(WorkspaceContext);
  const editorInput = useRef(null);
  useSyncEditorPersistence(workspaceRoot, syncPageId, flushRef, editorInput, {
    revision, onSyncReload, onStaleSnapshot,
  });

  return (
    <MilkdownProvider>
      <MilkdownMarkdownEditorInner
        documentKey={documentKey}
        syncPageId={syncPageId}
        editorInput={editorInput}
        text={text}
        pages={pages}
        onNavigate={onNavigate}
        onMarkdownUpdatedRef={onMarkdownUpdatedRef}
        className={className}
        editorGetRef={editorGetRef}
        focusEditorRef={focusEditorRef}
        onFocusChange={onFocusChange}
      />
    </MilkdownProvider>
  );
}
