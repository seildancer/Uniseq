import { useContext, useLayoutEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { history } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { Compartment, EditorSelection, EditorState } from "@codemirror/state";
import { drawSelection, EditorView, keymap } from "@codemirror/view";
import {
  collapseOnSelectionFacet, editorTheme, linkPlugin, livePreviewPlugin, markdownStylePlugin,
  mouseSelectingField, setMouseSelecting, tableField,
} from "codemirror-live-markdown";
import AutocompleteEditor from "./Autocomplete";
import { NoteNavigationContext, WorkspaceContext } from "../WorkspaceContext.js";
import { sourceSelection } from "../utils/aiChat.js";
import { trackEditorActivity } from "../utils/editorActivity.js";
import { externalMarkdownChange, preserveMarkdownLineEndings, readMarkdown, replaceExternalMarkdown } from "../utils/codeMirrorMarkdown";
import { pageMatchesRefText } from "../utils/pageRefs";
import { markdownBlockHighlight, thoughtCards } from "../plugins/markdownBlockHighlight";
import { markdownExtras } from "../plugins/markdownExtras";
import { noteMarkdownKeymap } from "../plugins/markdownKeymap";

// CodeMirror scrolls the caret independently of the browser's scroll padding.
const streamHeaderMargins = EditorView.coveredMargins.of((view) => {
  const { dom } = view;
  const labels = dom.closest(".stream-dual-wrap")?.querySelector(".stream-column-header");
  if (!labels) return null;
  const scroll = labels.closest(".editor-panel-scroll");
  const toolbar = scroll?.querySelector(".stream-toolbar-backdrop");
  const date = dom.closest(".stream-day-entry--focused")?.querySelector(".stream-day-entry-header");
  let top = Math.max(labels.getBoundingClientRect().bottom, date?.getBoundingClientRect().bottom ?? 0);
  if (toolbar) {
    // Scrolling the caret upward can bring the tools back after this measurement.
    let covered = toolbar.offsetHeight;
    if (scroll.closest(".editor-panel--stream-tabs")) {
      covered += labels.offsetHeight + (date?.offsetHeight ?? 0);
      // Leave the gap above the first line so its date also clears the tabs.
      if (date && view.state.selection.main.head === 0) covered += view.defaultLineHeight;
    }
    top = Math.max(top, scroll.getBoundingClientRect().top + covered);
  }
  return { elt: labels, top };
});

export default function CodeMirrorMarkdownEditor({
  documentKey,
  showCards = false,
  syncPageId = documentKey,
  revision,
  onSyncReload,
  onStaleSnapshot,
  text,
  pages,
  onNavigate,
  flushRef,
  onMarkdownUpdatedRef,
  className = "markdown-editor",
  editorGetRef = null,
  focusEditorRef = null,
  onFocusChange = null,
}) {
  const workspaceRoot = useContext(WorkspaceContext);
  const navigation = useContext(NoteNavigationContext);
  const activityRef = useRef(null);
  const parentRef = useRef(null);
  const viewRef = useRef(null);
  const refreshAutocompleteRef = useRef(null);
  const latestProps = useRef(null);
  latestProps.current = { text, revision, pages, onNavigate, onMarkdownUpdatedRef, onSyncReload, onStaleSnapshot, onFocusChange };

  useLayoutEffect(() => {
    const editingAccess = new Compartment();
    let opening = null;
    let placement = null;
    let finishOnCompositionEnd = false;
    let destroyed = false;
    const initialText = latestProps.current.text;
    function openPage(name) {
      const { pages: available, onNavigate: navigate } = latestProps.current;
      const existing = available.find((page) => pageMatchesRefText(page, name));
      if (existing) return navigate?.(existing.page_id);
      const pageId = `pages:${name}`;
      return invoke("create_page", { pageId }).then(() => navigate?.(pageId)).catch(console.error);
    }

    const view = new EditorView({
      parent: parentRef.current,
      state: EditorState.create({
        doc: initialText,
        extensions: [
          markdown({ base: markdownLanguage, addKeymap: false }),
          history(), window.matchMedia("(pointer: coarse)").matches ? [] : drawSelection(), EditorView.lineWrapping,
          EditorView.contentAttributes.of({ spellcheck: "false", "aria-label": "Markdown editor" }),
          EditorView.editorAttributes.compute([EditorState.readOnly], (state) => (
            state.readOnly ? { "data-editor-idle": "" } : {}
          )),
          editingAccess.of(EditorState.readOnly.of(true)),
          EditorState.transactionFilter.of((transaction) => (
            transaction.docChanged && transaction.startState.readOnly && !transaction.annotation(externalMarkdownChange)
              ? []
              : transaction
          )),
          preserveMarkdownLineEndings(initialText),
          keymap.of(noteMarkdownKeymap),
          collapseOnSelectionFacet.of(true), mouseSelectingField,
          livePreviewPlugin, markdownStylePlugin, editorTheme, tableField,
          linkPlugin({ onWikiLinkClick: openPage }),
          markdownExtras(workspaceRoot, openPage), markdownBlockHighlight,
          showCards ? [thoughtCards, streamHeaderMargins] : [],
          EditorView.domEventHandlers({
            beforeinput(_event, view) {
              return view.state.readOnly;
            },
            compositionend() {
              if (finishOnCompositionEnd) {
                setTimeout(() => {
                  if (finishOnCompositionEnd && !destroyed) leaveEditing();
                }, 50);
              }
              return false;
            },
            mousedown(event, view) {
              if (event.button === 0 && event.target.closest?.("a.cm-link-widget, .tag-link-hash")) {
                // Keep the rendered link mounted until its click handler runs.
                event.preventDefault();
                return true;
              }
              if (event.button === 0 && view.state.readOnly && view.contentDOM.contains(event.target)
                && !event.target.closest?.("input, button")) {
                placement = { coords: { x: event.clientX, y: event.clientY } };
                if (view.hasFocus) void enterEditing();
              }
              view.dispatch({ effects: setMouseSelecting.of(true) });
              return false;
            },
          }),
          EditorView.updateListener.of((update) => {
            if (update.view.hasFocus && update.transactions.some((tr) => (tr.docChanged || tr.selection)
              && !tr.annotation(externalMarkdownChange) && !tr.isUserEvent("input.complete"))) {
              refreshAutocompleteRef.current?.();
            }
            if (update.docChanged && update.transactions.some((tr) => tr.docChanged && !tr.annotation(externalMarkdownChange))) {
              latestProps.current.onMarkdownUpdatedRef.current?.(readMarkdown(update.state));
            }
          }),
        ],
      }),
    });

    viewRef.current = view;
    view.replaceExternalText = (source) => replaceExternalMarkdown(view, source);
    if (editorGetRef) editorGetRef.current = () => viewRef.current;
    const activity = trackEditorActivity({
      root: workspaceRoot,
      pageId: syncPageId,
      register: (args) => invoke("register_sync_editor", args),
      unregister: (args) => invoke("unregister_sync_editor", args),
      save: () => flushRef.current?.(readMarkdown(view.state)),
      refresh: async (localRevision) => {
        const matchesRevision = () => localRevision?.content_hash === latestProps.current.revision?.content_hash
          && localRevision?.len_bytes === latestProps.current.revision?.len_bytes;
        if (!destroyed && !matchesRevision()) {
          const { onStaleSnapshot, onSyncReload } = latestProps.current;
          await (onStaleSnapshot ?? onSyncReload)?.();
        }
        return !destroyed && matchesRevision();
      },
    });

    function selectPosition({ atEnd, point, coords }) {
      const rect = view.contentDOM.getBoundingClientRect();
      const location = coords ?? (point && {
        x: rect.left + rect.width * point.xRatio,
        y: rect.top + rect.height * point.yRatio,
      });
      const position = location ? view.posAtCoords(location, false) : null;
      const target = position ?? (atEnd ? view.state.doc.length : null);
      if (target != null) view.dispatch({ selection: EditorSelection.cursor(target), scrollIntoView: true });
    }

    function enterEditing() {
      finishOnCompositionEnd = false;
      if (!view.state.readOnly) return Promise.resolve(true);
      if (opening) return opening;
      const attempt = activity.focus().then((ready) => {
        if (opening !== attempt) return false;
        opening = null;
        if (!ready) return false;
        view.dispatch({ effects: editingAccess.reconfigure(EditorState.readOnly.of(false)) });
        if (placement && (placement.atEnd || view.state.selection.main.empty)) selectPosition(placement);
        placement = null;
        latestProps.current.onFocusChange?.(true);
        return true;
      });
      opening = attempt;
      return attempt;
    }

    function leaveEditing() {
      finishOnCompositionEnd = view.composing;
      if (finishOnCompositionEnd) return;
      opening = null;
      placement = null;
      if (!view.state.readOnly) {
        view.dispatch({ effects: editingAccess.reconfigure(EditorState.readOnly.of(true)) });
        latestProps.current.onFocusChange?.(false);
      }
      void activity.blur().catch(console.error);
    }

    function focusEditor(options = {}) {
      if (view.state.readOnly) placement = options;
      else selectPosition(options);
      view.focus();
      void enterEditing();
      return true;
    }

    view.requestEditing = () => {
      if (!view.dom.contains(document.activeElement)) view.focus();
      return enterEditing();
    };
    activityRef.current = { enterEditing, leaveEditing };

    function clearMouseSelection() {
      if (view.state.field(mouseSelectingField)) view.dispatch({ effects: setMouseSelecting.of(false) });
    }
    function onWindowFocus() {
      if (view.dom.contains(document.activeElement)) void enterEditing();
    }
    function onWindowBlur() {
      if (view.dom.contains(document.activeElement)) leaveEditing();
    }
    document.addEventListener("mouseup", clearMouseSelection);
    window.addEventListener("focus", onWindowFocus);
    window.addEventListener("blur", onWindowBlur);
    if (focusEditorRef) {
      focusEditorRef.current = (options) => focusEditor({ atEnd: true, ...options });
    }

    return () => {
      destroyed = true;
      opening = null;
      activityRef.current = null;
      void activity.close().catch(console.error);
      document.removeEventListener("mouseup", clearMouseSelection);
      window.removeEventListener("focus", onWindowFocus);
      window.removeEventListener("blur", onWindowBlur);
      view.destroy();
      viewRef.current = null;
      if (editorGetRef) editorGetRef.current = null;
      if (focusEditorRef) focusEditorRef.current = null;
    };
  }, [documentKey, syncPageId, workspaceRoot, editorGetRef, focusEditorRef, flushRef, showCards]);

  useLayoutEffect(() => {
    const target = navigation?.target;
    if (!target || target.pageId !== documentKey || target.root !== workspaceRoot) return;
    const frame = requestAnimationFrame(() => {
      const view = viewRef.current;
      const range = !view.dom.closest("[inert]") && sourceSelection(readMarkdown(view.state), target.passage);
      if (range) {
        view.dispatch({
          selection: range,
          effects: EditorView.scrollIntoView(range.anchor, { y: "center" }),
        });
      }
      navigation.revealed(target, Boolean(range));
    });
    return () => cancelAnimationFrame(frame);
  }, [navigation, documentKey, workspaceRoot]);

  return (
    <AutocompleteEditor
      get={() => viewRef.current}
      refreshAutocompleteRef={refreshAutocompleteRef}
      pages={pages}
      className={className}
      onFocusChange={(focused) => {
        if (focused) void activityRef.current?.enterEditing();
        else activityRef.current?.leaveEditing();
      }}
    >
      <div className="markdown-editor-view" ref={parentRef} />
    </AutocompleteEditor>
  );
}
