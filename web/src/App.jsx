import { startTransition, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import { NoteNavigationContext, WorkspaceContext } from "./WorkspaceContext.js";
import Editor from "./Editor.jsx";
import EditorBreadcrumb, { breadcrumbItemsForPageId } from "./components/EditorBreadcrumb.jsx";
import AiChatPanel from "./components/AiChatPanel.jsx";
import DiaryPinReset from "./components/DiaryPinReset.jsx";
import {
  cacheAiChatModels,
  loadAiChatApiKey,
  readCachedAiChatModels,
  saveAiChatApiKey,
} from "./utils/aiChatSettings.js";
import LinkedReferences from "./components/LinkedReferences.jsx";
import StreamWorkspace from "./components/StreamWorkspace.jsx";
import SyncConflictComparison from "./components/SyncConflictComparison.jsx";
import { WorkspaceSyncIndicator, WorkspaceSyncRetry } from "./components/WorkspaceSyncProgress.jsx";
import WorkspaceSearch, { SearchIcon } from "./components/WorkspaceSearch.jsx";
import { areArraysEqual } from "./utils/arrays.js";
import pageLeafName from "./utils/pageLeafName.js";
import { todayDateName } from "./utils/streamDates.js";
import {
  DEFAULT_AI_CHAT_MODEL,
  FALLBACK_AI_CHAT_MODELS,
  applyLoadedAiChatSession,
  applySyncedAiChatSession,
  applyOpenedAiChatSession,
  beginAiChatResponse,
  appendAiChatDelta,
  buildAiChatContextSpec,
  createClosedAiChatState,
  createOpeningAiChatState,
  normalizeAiChatModel,
  reopenAiChatState,
  resolveAiChatModel,
  shouldStartAiChatForSelection,
} from "./utils/aiChat.js";
import {
  dateHasContentForSelection,
  isDiaryStream,
  orderStreamNamesForDisplay,
  readStreamName,
  readDualStreamNames,
  readSelectedStreamDate,
  selectionForPageId,
  EMPTY_STREAM_RELOADS,
  updateStreamReloads,
} from "./utils/streamWorkspace.js";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { platform } from "@tauri-apps/plugin-os";
import { useMobileKeyboard, useMobileKeyboardForced } from "./hooks/useMobileKeyboard.js";
import { useMobilePanelSwipe } from "./hooks/useMobilePanelSwipe.js";
import { useDiaryPrivacy } from "./hooks/useDiaryPrivacy.js";
import { MobileKeyboardBar } from "./components/MobileKeyboardBar.jsx";
import { coerceSyncProgress, createSyncProgressStore, syncPathLabel } from "./utils/syncProgress.js";
import { resolveRemoteWorkspaceSelection, retainRemoteWorkspaceSelection } from "./utils/remoteWorkspace.js";
import { attachTouchDragListeners, startLongPressTouchDrag } from "./utils/touchDrag.js";
import { readWorkspaceNavigation, writeWorkspaceNavigation } from "./utils/workspaceNavigation.js";

const INITIAL_CREATE_STATE = {
  parentPath: "",
  folderName: "",
};

const INITIAL_REMOTE_LOCAL_STATE = {
  parentPath: "",
  folderName: "",
};

const INITIAL_REMOTE_STATE = {
  provider: "uniseq",
  syncRootUrl: "",
  uniseqAccount: "",
  workspaces: [],
  selectedWorkspaceId: "",
  newWorkspaceName: "",
  loadedRootUrl: "",
  authDiscovery: null,
  authToken: "",
  refreshToken: "",
  authLoadedRootUrl: "",
  loginEmail: "",
  loginPassword: "",
  loginMode: "login",
  loggedInEmail: "",
};

const ROOT_PARENT_KEY = "__root__";
const DRAG_LONG_PRESS_MS = 260;
const DRAG_MOVE_SLOP_PX = 8;
const AUTO_EXPAND_ON_HOVER_MS = 600;
const SIDEBAR_WIDTH_STORAGE_KEY = "workspaceSidebarWidth";
const SIDEBAR_COLLAPSED_STORAGE_KEY = "workspaceSidebarCollapsed";
const HIDE_EMPTY_STREAM_DATES_STORAGE_KEY = "hideEmptyStreamDates";
const EXPANDED_PAGE_IDS_STORAGE_KEY_PREFIX = "expandedPageIds:";
const AI_CHAT_MODEL_STORAGE_KEY = "aiChatOpenAiModel";
const SIDEBAR_MIN_WIDTH_PX = 280;
const SIDEBAR_COLLAPSED_WIDTH_PX = 52;
const MOBILE_WINDOW_CHROME_MEDIA_QUERY = "(max-width: 820px), (pointer: coarse)";
const STREAM_ORDER_STORAGE_KEY_PREFIX = "streamOrder:";
const UNISEQ_SYNC_ROOT_PREFIX = import.meta.env.VITE_SYNC_ROOT_PREFIX ?? "https://sync.example.com";
const SUPABASE_URL = import.meta.env.VITE_SUPABASE_URL ?? "";
const SUPABASE_PUBLISHABLE_KEY = import.meta.env.VITE_SUPABASE_PUBLISHABLE_KEY ?? "";

const appWindow = getCurrentWindow();

function readExpandedPageIds(rootPath) {
  if (!rootPath) return {};

  try {
    const stored = JSON.parse(localStorage.getItem(`${EXPANDED_PAGE_IDS_STORAGE_KEY_PREFIX}${rootPath}`));
    if (Array.isArray(stored)) {
      const pageIds = stored.filter((pageId) => typeof pageId === "string");
      return Object.fromEntries(pageIds.map((pageId) => [pageId, true]));
    }
  } catch {
    // Ignore unavailable or malformed local settings.
  }
  return {};
}

function defaultStreamSelection() {
  return { kind: "stream_dual", dateName: todayDateName() };
}

function pageLabel(page) {
  return page.title || pageLeafName(page.page_id) || page.page_id;
}

function PageTreeMenu({
  isOpen,
  onToggle,
  onRename,
  onMove,
  onDelete,
}) {
  const buttonRef = useRef(null);
  const dropdownRef = useRef(null);
  const [menuPosition, setMenuPosition] = useState(null);

  useLayoutEffect(() => {
    if (!isOpen) {
      setMenuPosition(null);
      return undefined;
    }

    function updateMenuPosition() {
      const button = buttonRef.current;
      const dropdown = dropdownRef.current;
      if (!button || !dropdown) {
        return;
      }

      const buttonRect = button.getBoundingClientRect();
      const dropdownRect = dropdown.getBoundingClientRect();
      const viewportWidth = window.innerWidth;
      const viewportHeight = window.innerHeight;
      const viewportMargin = 8;
      const gap = 4;
      const spaceAbove = Math.max(0, buttonRect.top - viewportMargin - gap);
      const spaceBelow = Math.max(0, viewportHeight - buttonRect.bottom - viewportMargin - gap);
      const openUpward = spaceBelow < dropdownRect.height && spaceAbove > spaceBelow;
      const availableHeight = openUpward ? spaceAbove : spaceBelow;
      const unclampedTop = openUpward
        ? buttonRect.top - dropdownRect.height - gap
        : buttonRect.bottom + gap;
      const unclampedLeft = buttonRect.right - dropdownRect.width;
      const maxTop = Math.max(viewportMargin, viewportHeight - viewportMargin - dropdownRect.height);
      const maxLeft = Math.max(viewportMargin, viewportWidth - viewportMargin - dropdownRect.width);

      setMenuPosition({
        top: Math.min(Math.max(viewportMargin, unclampedTop), maxTop),
        left: Math.min(Math.max(viewportMargin, unclampedLeft), maxLeft),
        maxHeight: Math.max(0, availableHeight),
        placement: openUpward ? "top" : "bottom",
      });
    }

    updateMenuPosition();
    window.addEventListener("resize", updateMenuPosition);
    window.addEventListener("scroll", updateMenuPosition, true);
    return () => {
      window.removeEventListener("resize", updateMenuPosition);
      window.removeEventListener("scroll", updateMenuPosition, true);
    };
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) {
      return undefined;
    }

    function handleKeyDown(event) {
      if (event.key === "Escape") {
        onToggle();
      }
    }

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [isOpen, onToggle]);

  return (
    <div className="page-tree-menu-wrap">
      <button
        ref={buttonRef}
        className="page-tree-action-btn"
        type="button"
        aria-label="More options"
        aria-haspopup="menu"
        aria-expanded={isOpen}
        onClick={onToggle}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" fill="currentColor" aria-hidden="true">
          <circle cx="3" cy="8" r="1.5" />
          <circle cx="8" cy="8" r="1.5" />
          <circle cx="13" cy="8" r="1.5" />
        </svg>
      </button>
      {isOpen && createPortal(
        <div
          ref={dropdownRef}
          className="page-tree-dropdown"
          data-placement={menuPosition?.placement ?? "bottom"}
          role="menu"
          style={menuPosition
            ? {
                top: menuPosition.top,
                left: menuPosition.left,
                maxHeight: menuPosition.maxHeight,
              }
            : { visibility: "hidden" }}
        >
          <button
            className="page-tree-dropdown-item"
            type="button"
            role="menuitem"
            onClick={onRename}
          >
            Rename
          </button>
          <button
            className="page-tree-dropdown-item"
            type="button"
            role="menuitem"
            onClick={onMove}
          >
            Move
          </button>
          <button
            className="page-tree-dropdown-item"
            type="button"
            role="menuitem"
            onClick={onDelete}
          >
            Delete
          </button>
        </div>,
        document.body,
      )}
    </div>
  );
}

function parentOrderKey(parentPageId) {
  return parentPageId ?? ROOT_PARENT_KEY;
}

function orderChildPageIdsForParent(pages, parentPageId, pageOrderByParent) {
  const siblings = pages
    .filter((page) => (page.parent_page_id ?? null) === (parentPageId ?? null))
    .map((page) => page.page_id);
  const siblingSet = new Set(siblings);
  const stored = pageOrderByParent[parentOrderKey(parentPageId)] ?? [];
  const ordered = stored.filter((pageId) => siblingSet.has(pageId));
  const seen = new Set(ordered);
  ordered.push(...siblings.filter((pageId) => !seen.has(pageId)).sort((left, right) => left.localeCompare(right)));
  return ordered;
}

function buildPageTree(pages, pageOrderByParent) {
  const childrenByParent = new Map();
  const pagesById = new Map(pages.map((page) => [page.page_id, page]));

  for (const page of pages) {
    const parentId = page.parent_page_id ?? null;
    const siblings = childrenByParent.get(parentId) ?? [];
    siblings.push(page);
    childrenByParent.set(parentId, siblings);
  }

  const buildNodes = (parentId = null) => {
    const orderedChildIds = orderChildPageIdsForParent(pages, parentId, pageOrderByParent);
    const nodes = orderedChildIds.map((pageId) => {
      const page = pagesById.get(pageId);
      if (!page) {
        return null;
      }
      const children = buildNodes(page.page_id);

      return {
        page,
        children,
      };
    }).filter(Boolean);

    return nodes;
  };

  return buildNodes(null);
}

function collectAncestorPageIds(pageId, pagesById) {
  const ancestorPageIds = [];
  let currentPage = pagesById.get(pageId) ?? null;

  while (currentPage?.parent_page_id) {
    ancestorPageIds.push(currentPage.parent_page_id);
    currentPage = pagesById.get(currentPage.parent_page_id) ?? null;
  }

  return ancestorPageIds;
}

function remapSubtreePageId(pageId, sourcePageId, targetPageId) {
  if (!pageId || !sourcePageId || !targetPageId) {
    return pageId;
  }

  if (pageId === sourcePageId) {
    return targetPageId;
  }

  if (pageId.startsWith(sourcePageId + "/")) {
    return targetPageId + pageId.slice(sourcePageId.length);
  }

  return pageId;
}

function isPageInSubtree(pageId, rootPageId) {
  if (typeof pageId !== "string" || typeof rootPageId !== "string") {
    return false;
  }

  return pageId === rootPageId || pageId.startsWith(rootPageId + "/");
}

function parseStreamPageId(pageId) {
  if (typeof pageId !== "string" || !pageId.startsWith("stream:")) {
    return null;
  }

  const normalizedPageId = pageId.slice("stream:".length);
  const separatorIndex = normalizedPageId.indexOf("/");
  if (separatorIndex <= 0 || separatorIndex >= normalizedPageId.length - 1) {
    return null;
  }

  return {
    streamName: normalizedPageId.slice(0, separatorIndex),
    dateName: normalizedPageId.slice(separatorIndex + 1),
  };
}

function remapPageOrderEntries(pageOrderByParent, sourcePageId, targetPageId) {
  const next = {};

  for (const [parentKey, orderedIds] of Object.entries(pageOrderByParent)) {
    const remappedParentKey =
      parentKey === ROOT_PARENT_KEY
        ? parentKey
        : remapSubtreePageId(parentKey, sourcePageId, targetPageId);
    const existing = next[remappedParentKey] ?? [];
    const seen = new Set(existing);

    for (const orderedId of orderedIds) {
      const remappedId = remapSubtreePageId(orderedId, sourcePageId, targetPageId);
      if (!seen.has(remappedId)) {
        existing.push(remappedId);
        seen.add(remappedId);
      }
    }

    next[remappedParentKey] = existing;
  }

  return next;
}

function removePageOrderEntries(pageOrderByParent, sourcePageId) {
  return Object.fromEntries(
    Object.entries(pageOrderByParent)
      .filter(([parentKey]) => parentKey === ROOT_PARENT_KEY || !isPageInSubtree(parentKey, sourcePageId))
      .map(([parentKey, orderedIds]) => [
        parentKey,
        orderedIds.filter((pageId) => !isPageInSubtree(pageId, sourcePageId)),
      ]),
  );
}

function insertPageIdRelative(orderedIds, movingPageId, targetPageId, mode) {
  const filtered = orderedIds.filter((pageId) => pageId !== movingPageId);
  const targetIndex = filtered.indexOf(targetPageId);
  if (targetIndex < 0) {
    return [...filtered, movingPageId];
  }

  const insertIndex = mode === "before" ? targetIndex : targetIndex + 1;
  return [
    ...filtered.slice(0, insertIndex),
    movingPageId,
    ...filtered.slice(insertIndex),
  ];
}

function normalizeError(error) {
  if (error && typeof error === "object" && "message" in error) {
    return {
      code: error.code ?? "unknown_error",
      message: error.message,
      path: error.path ?? null,
    };
  }

  return {
    code: "unknown_error",
    message: typeof error === "string" ? error : "Unknown error",
    path: null,
  };
}

function childPageMergeError() {
  return {
    code: "invalid_page_merge",
    message: "Can't merge a page that has subpages. Move or delete its subpages first, or rename it to a new name.",
    path: null,
  };
}

async function callSupabaseAuth(email, password, isSignup) {
  const url = isSignup
    ? `${SUPABASE_URL}/auth/v1/signup`
    : `${SUPABASE_URL}/auth/v1/token?grant_type=password`;
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      apikey: SUPABASE_PUBLISHABLE_KEY,
    },
    body: JSON.stringify({ email, password, ...(isSignup && { email_redirect_to: "uniseq://auth/callback" }) }),
  });
  const data = await response.json();
  if (!response.ok) {
    throw new Error(data.error_description ?? data.message ?? data.msg ?? "Authentication failed");
  }
  return data;
}

function formatError(error) {
  if (!error) {
    return "";
  }

  return error.path ? `${error.message} (${error.path})` : error.message;
}

function syncRootFromRemoteState(remoteState) {
  if (remoteState.provider === "uniseq") {
    const account = remoteState.uniseqAccount.trim().replace(/^\/+|\/+$/g, "");
    return account ? `${UNISEQ_SYNC_ROOT_PREFIX}/${account}` : "";
  }
  return remoteState.syncRootUrl.trim();
}

function uniseqAccountFromSyncRootUrl(syncRootUrl) {
  const prefix = `${UNISEQ_SYNC_ROOT_PREFIX}/`;
  return typeof syncRootUrl === "string" && syncRootUrl.startsWith(prefix)
    ? syncRootUrl.slice(prefix.length)
    : "";
}

function selectedRemoteWorkspace(remoteState) {
  return remoteState.workspaces.find((workspace) => workspace.id === remoteState.selectedWorkspaceId) ?? null;
}

function workspaceNameFromRootPath(rootPath) {
  if (!rootPath) {
    return "";
  }
  const parts = rootPath.split(/[\\/]/).filter(Boolean);
  return parts.at(-1) ?? "";
}

function syncAuthKindFromDiscovery(discovery) {
  return discovery?.auth?.type === "bearer" ? "bearer" : "none";
}

function syncRequiresBearer(remoteState) {
  return syncAuthKindFromDiscovery(remoteState.authDiscovery) === "bearer";
}

function syncStatusLabel(status) {
  switch (status?.kind) {
    case "synced":
      return "Synced";
    case "syncing":
      return "Syncing";
    case "conflict":
      return "Conflict";
    case "ready":
      return "Ready";
    case "error":
      return "Error";
    default:
      return status?.enabled ? "Sync" : "Off";
  }
}

function syncProviderLabel(provider) {
  return provider === "uniseq" ? "Uniseq Sync" : "Custom URL";
}

function sameRevision(left, right) {
  if (left === right) return true;
  if (!left || !right) return left === right;
  return left.len_bytes === right.len_bytes && left.content_hash === right.content_hash;
}

function formatUnixTimestamp(unixSeconds) {
  if (!Number.isFinite(unixSeconds)) {
    return "Never";
  }
  return new Date(unixSeconds * 1000).toLocaleString();
}

function readStoredAiChatModel() {
  try {
    return normalizeAiChatModel(localStorage.getItem(AI_CHAT_MODEL_STORAGE_KEY) ?? DEFAULT_AI_CHAT_MODEL);
  } catch {
    return DEFAULT_AI_CHAT_MODEL;
  }
}

function persistAiChatModel(model) {
  try {
    localStorage.setItem(AI_CHAT_MODEL_STORAGE_KEY, normalizeAiChatModel(model));
  } catch {
    // Ignore storage failures and keep the model only in memory.
  }
}

function remoteProviderStatePatch(provider) {
  return {
    provider,
    uniseqAccount: "",
    workspaces: [],
    selectedWorkspaceId: "",
    newWorkspaceName: "",
    loadedRootUrl: "",
    authDiscovery: null,
    authToken: "",
    refreshToken: "",
    authLoadedRootUrl: "",
    loginEmail: "",
    loginPassword: "",
    loginMode: "login",
    loggedInEmail: "",
  };
}

function clearRemoteLoginState(current) {
  return {
    ...current,
    loggedInEmail: "",
    uniseqAccount: "",
    authToken: "",
    refreshToken: "",
    authDiscovery: null,
    authLoadedRootUrl: "",
    workspaces: [],
    selectedWorkspaceId: "",
    newWorkspaceName: "",
    loadedRootUrl: "",
    loginPassword: "",
  };
}

function PageTree({
  nodes,
  depth = 0,
  expandedPageIds,
  selectedPageId,
  onSelectPage,
  onTogglePageTree,
  pageMenuOpenId,
  onPageMenuToggle,
  onRename,
  onMove,
  onDelete,
  onAddSubpage,
  pickerMode = false,
  pickerValue = "",
  onPickerSelect,
  disabledIds = new Set(),
  dragState = null,
  onDragItemPointerDown,
  onDragItemTouchStart,
}) {
  return (
    <ul className={depth === 0 ? "page-tree" : "page-tree page-tree--nested"}>
      {nodes.map(({ page, children }) => {
        const hasChildren = children.length > 0;
        const isExpanded = Boolean(expandedPageIds[page.page_id]);
        const isActive = !pickerMode && page.page_id === selectedPageId;
        const isPicked = pickerMode && page.page_id === pickerValue;
        const isMenuOpen = !pickerMode && pageMenuOpenId === page.page_id;
        const isDisabled = pickerMode && disabledIds.has(page.page_id);
        const isDragged = dragState?.sourcePageId === page.page_id;
        const hoverMode = dragState?.hover?.pageId === page.page_id ? dragState.hover.mode : null;
        const rowClassName = [
          "page-tree-row",
          isActive ? "page-tree-row--active" : "",
          isPicked ? "page-tree-row--picked" : "",
          isDisabled ? "page-tree-row--disabled" : "",
          isMenuOpen ? "page-tree-row--menu-open" : "",
          isDragged ? "page-tree-row--dragged" : "",
          hoverMode === "before" ? "page-tree-row--drop-before" : "",
          hoverMode === "after" ? "page-tree-row--drop-after" : "",
          hoverMode === "child" ? "page-tree-row--drop-child" : "",
        ].filter(Boolean).join(" ");

        return (
          <li key={page.page_id} className="page-tree-node">
            <div
              className={rowClassName}
              style={{ "--page-tree-depth": depth }}
              data-page-row="true"
              data-page-id={page.page_id}
            >
              {hasChildren ? (
                <button
                  className="page-tree-toggle"
                  type="button"
                  aria-label={isExpanded ? "Collapse page" : "Expand page"}
                  aria-expanded={isExpanded}
                  onClick={() => onTogglePageTree(page.page_id)}
                >
                  <span
                    className={
                      isExpanded
                        ? "page-tree-caret page-tree-caret--expanded"
                        : "page-tree-caret"
                    }
                  >
                    <svg viewBox="0 0 8 12" width="7" height="10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                      <path d="M2 1.5 6 6 2 10.5" />
                    </svg>
                  </span>
                </button>
              ) : (
                <span
                  className="page-tree-toggle page-tree-toggle--placeholder"
                  aria-hidden="true"
                />
              )}

              <button
                className="page-tree-item"
                type="button"
                disabled={isDisabled}
                data-no-window-drag="true"
                onPointerDown={(event) => {
                  if (!pickerMode && !isDisabled) {
                    onDragItemPointerDown?.(event, page.page_id, pageLabel(page));
                  }
                }}
                onTouchStart={(event) => {
                  if (!pickerMode && !isDisabled) {
                    onDragItemTouchStart?.(event, page.page_id, pageLabel(page));
                  }
                }}
                onClick={() => {
                  if (pickerMode) {
                    if (!isDisabled) onPickerSelect?.(page.page_id);
                  } else {
                    onSelectPage(page.page_id);
                  }
                }}
              >
                <span className="page-tree-title">{pageLabel(page)}</span>
              </button>

              {!pickerMode && (
                <div className="page-tree-actions">
                  <PageTreeMenu
                    isOpen={isMenuOpen}
                    onToggle={() => onPageMenuToggle(page.page_id)}
                    onRename={() => onRename(page.page_id)}
                    onMove={() => onMove(page.page_id)}
                    onDelete={() => onDelete(page.page_id)}
                  />
                  <button
                    className="page-tree-action-btn"
                    type="button"
                    aria-label="Add subpage"
                    onClick={() => onAddSubpage?.(page.page_id)}
                  >
                    <svg viewBox="0 0 10 10" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
                      <path d="M5 1v8M1 5h8" />
                    </svg>
                  </button>
                </div>
              )}
            </div>

            {hasChildren && isExpanded ? (
              <PageTree
                nodes={children}
                depth={depth + 1}
                expandedPageIds={expandedPageIds}
                selectedPageId={selectedPageId}
                onSelectPage={onSelectPage}
                onTogglePageTree={onTogglePageTree}
                pageMenuOpenId={pageMenuOpenId}
                onPageMenuToggle={onPageMenuToggle}
                onRename={onRename}
                onMove={onMove}
                onDelete={onDelete}
                onAddSubpage={onAddSubpage}
                pickerMode={pickerMode}
                pickerValue={pickerValue}
                onPickerSelect={onPickerSelect}
                disabledIds={disabledIds}
                dragState={dragState}
                onDragItemPointerDown={onDragItemPointerDown}
                onDragItemTouchStart={onDragItemTouchStart}
              />
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

function WindowMinimizeIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M2 6.5h8" />
    </svg>
  );
}

function WindowBackIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M7.75 2.5 4 6l3.75 3.5" />
    </svg>
  );
}

function WindowAiIcon({ open }) {
  return (
    <svg className="window-control-icon" viewBox="0 0 16 16" aria-hidden="true">
      {open ? (
        <path d="M7 3.5 2.5 8 7 12.5M3 8h10.5" />
      ) : (
        <>
          <path d="M8 1.8 9.2 5l3.2 1.2L9.2 7.4 8 10.6 6.8 7.4 3.6 6.2 6.8 5 8 1.8Z" />
          <path d="M12.4 9.4 13 11l1.6.6-1.6.6-.6 1.6-.6-1.6-1.6-.6 1.6-.6.6-1.6Z" />
        </>
      )}
    </svg>
  );
}

function WindowForwardIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M4.25 2.5 8 6l-3.75 3.5" />
    </svg>
  );
}

function WindowEyeOpenIcon() {
  return (
    <svg className="window-control-toggle-icon" viewBox="0 0 16 12" aria-hidden="true">
      <path d="M1.5 6C4 1.5 12 1.5 14.5 6C12 10.5 4 10.5 1.5 6Z" />
      <circle cx="8" cy="6" r="2" />
    </svg>
  );
}

function WindowEyeClosedIcon() {
  return (
    <svg className="window-control-toggle-icon" viewBox="0 0 16 12" aria-hidden="true">
      <path d="M2 1.5 14 10.5" />
      <path d="M5 4C3.2 5.2 1.5 6.5 1.5 6.5C4 10.5 12 10.5 14.5 6.5" />
      <path d="M9.5 2.5C11.5 3.5 13.5 5.2 14.5 6.5" />
    </svg>
  );
}

function WindowRefreshIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M9.1 4.2A4 4 0 1 0 10 7" />
      <path d="M9 2.6v2.3h-2.3" />
    </svg>
  );
}

function WindowMaximizeIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <rect x="2.25" y="2.25" width="7.5" height="7.5" rx="0.6" />
    </svg>
  );
}

function WindowRestoreIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M4.25 2.25h5.5v5.5" />
      <path d="M7.75 4.25h-5.5v5.5h5.5z" />
    </svg>
  );
}

function WindowCloseIcon() {
  return (
    <svg className="window-control-icon" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M3 3l6 6" />
      <path d="M9 3l-6 6" />
    </svg>
  );
}

export default function App() {
  const {
    isMobile,
    isKeyboardVisible,
    keyboardHeight,
    visibleViewportHeight,
  } = useMobileKeyboard(); //useMobileKeyboardForced();

  const didAttemptBootRef = useRef(false);
  const isBootEffectMountedRef = useRef(false);

  const [darkMode, setDarkMode] = useState(() => {
    const stored = localStorage.getItem("theme");
    if (stored) return stored === "dark";
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  });
  const [mode, setMode] = useState("booting");
  const [workspace, setWorkspace] = useState(null);
  const workspaceSessionRef = useRef(0);
  const workspaceRoot = workspace?.root_path;
  const [pages, setPages] = useState([]);
  const [pageOrderByParent, setPageOrderByParent] = useState({});
  const [streamNames, setStreamNames] = useState([]);
  const [streamOrder, setStreamOrder] = useState([]);
  const diaryPrivacy = useDiaryPrivacy(workspace);
  const [hideEmptyStreamDates, setHideEmptyStreamDates] = useState(
    () => (localStorage.getItem(HIDE_EMPTY_STREAM_DATES_STORAGE_KEY) ?? "true") === "true",
  );
  const [selectionHistoryState, setSelectionHistoryState] = useState(() => ({
    rootPath: null,
    entries: [defaultStreamSelection()],
    index: 0,
  }));
  const [lastStreamDate, setLastStreamDate] = useState(() => todayDateName());
  const [streamReloads, setStreamReloads] = useState(EMPTY_STREAM_RELOADS);
  const [selectedPageText, setSelectedPageText] = useState("");
  const [selectedPageRevision, setSelectedPageRevision] = useState(null);
  const [referenceResult, setReferenceResult] = useState(null);
  const [aiChat, setAiChat] = useState(() => (
    createClosedAiChatState("", readStoredAiChatModel())
  ));
  const [aiChatKeyLoading, setAiChatKeyLoading] = useState(true);
  const [aiChatKeyError, setAiChatKeyError] = useState("");
  const aiChatKeyLoadRef = useRef(null);
  useEffect(() => {
    let active = true;
    aiChatKeyLoadRef.current ??= loadAiChatApiKey(invoke, localStorage);
    aiChatKeyLoadRef.current
      .then((apiKey) => {
        if (active) setAiChat((current) => ({ ...current, apiKey }));
      })
      .catch((error) => {
        if (active) setAiChatKeyError(`Could not load your saved API key: ${formatError(normalizeError(error))}`);
      })
      .finally(() => {
        if (active) setAiChatKeyLoading(false);
      });
    return () => { active = false; };
  }, []);
  const [aiChatModels, setAiChatModels] = useState(() => readCachedAiChatModels(localStorage));
  const [aiChatModelError, setAiChatModelError] = useState("");
  const [aiModelRefresh, setAiModelRefresh] = useState(0);
  const [aiHistoryState, setAiHistoryState] = useState("loading");
  const aiHistoryRequestRef = useRef(0);
  const aiChatModelRequestRef = useRef(null);
  useEffect(() => {
    if (!aiChat.apiKey) return;
    setAiChatModelError("");
    const request = invoke("list_ai_chat_models");
    aiChatModelRequestRef.current = request;
    request
      .then((models) => {
        if (aiChatModelRequestRef.current !== request) return;
        cacheAiChatModels(localStorage, models);
        setAiChatModels(models);
      })
      .catch(() => {
        if (aiChatModelRequestRef.current !== request) return;
        setAiChatModels((current) => current ?? FALLBACK_AI_CHAT_MODELS);
        setAiChatModelError("Could not refresh OpenAI models.");
      });
    return () => { aiChatModelRequestRef.current = null; };
  }, [aiChat.apiKey, aiModelRefresh]);
  const aiChatModel = resolveAiChatModel(aiChat.model, aiChatModels ?? []);
  const [loadedPageId, setLoadedPageId] = useState(null);
  const currentReferences = referenceResult?.pageId === loadedPageId ? referenceResult : null;
  const linkedRefs = currentReferences?.entries ?? [];
  const [startupError, setStartupError] = useState(null);
  const [actionError, setActionError] = useState(null);
  const [notice, setNotice] = useState(null);
  const [busyAction, setBusyAction] = useState("");
  const [createState, setCreateState] = useState(INITIAL_CREATE_STATE);
  const [icloudFolderName, setIcloudFolderName] = useState("");
  const [remoteLocalState, setRemoteLocalState] = useState(INITIAL_REMOTE_LOCAL_STATE);
  const [remoteOpenStep, setRemoteOpenStep] = useState("remote");
  const [remoteState, setRemoteState] = useState(INITIAL_REMOTE_STATE);
  const [onboardingTab, setOnboardingTab] = useState("create");
  const [remoteOpenTab, setRemoteOpenTab] = useState("uniseq");
  const [syncStatus, setSyncStatus] = useState(null);
  const [initialPullProgress, setInitialPullProgress] = useState(null);
  const [workspaceSyncProgress] = useState(createSyncProgressStore);
  const [foregroundSync, setForegroundSync] = useState(null);
  const [startupSyncError, setStartupSyncError] = useState(null);
  const manualSyncRunningRef = useRef(false);
  const backgroundSyncListenerReadyRef = useRef(Promise.resolve());
  const syncProgressListenerReadyRef = useRef(Promise.resolve());
  const remoteOpenRunningRef = useRef(false);
  const retryRemoteOnReturnRef = useRef(false);
  const refreshSyncedFileRef = useRef(null);
  const [syncConflictDetail, setSyncConflictDetail] = useState(null);
  const [expandedPageIds, setExpandedPageIds] = useState({});
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef(null);
  const [pageMenuOpenId, setPageMenuOpenId] = useState(null);
  const [modal, setModal] = useState(null);
  const [resettingDiaryPin, setResettingDiaryPin] = useState(false);
  const [renameValue, setRenameValue] = useState("");
  const [editorRenameValue, setEditorRenameValue] = useState("");
  const [moveTarget, setMoveTarget] = useState("");
  const [dragState, setDragState] = useState(null);
  const [aiSplitRequested, setAiSplitRequested] = useState(false);
  const [aiWorkspaceWidth, setAiWorkspaceWidth] = useState(0);
  const [aiPreferredWidth, setAiPreferredWidth] = useState(() => {
    const width = Number(localStorage.getItem("aiChatSplitWidth"));
    return Number.isFinite(width) && width >= 320 ? width : 0;
  });
  const aiWorkspaceBodyRef = useRef(null);
  const canSplitAi = !isMobile && aiWorkspaceWidth >= 770;
  const aiSplit = aiChat.isOpen && aiSplitRequested && canSplitAi;
  const aiMaxWidth = Math.max(320, aiWorkspaceWidth - 450);
  const aiSplitWidth = Math.min(aiMaxWidth, Math.max(320, aiPreferredWidth || Math.round(aiWorkspaceWidth * 0.4)));

  function resizeAiChat(width) {
    setAiPreferredWidth(Math.min(aiMaxWidth, Math.max(320, Math.round(width))));
  }

  useEffect(() => {
    if (aiPreferredWidth) localStorage.setItem("aiChatSplitWidth", String(aiPreferredWidth));
  }, [aiPreferredWidth]);

  useLayoutEffect(() => {
    if (!aiChat.isOpen || isMobile) return;
    const body = aiWorkspaceBodyRef.current;
    const sidebar = body?.querySelector(":scope > .workspace-sidebar");
    if (!body || !sidebar) return;
    function measure() {
      const reserved = sidebar.getBoundingClientRect().width;
      setAiWorkspaceWidth(Math.floor(body.clientWidth - reserved - 12));
    }
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    observer.observe(sidebar);
    measure();
    return () => observer.disconnect();
  }, [aiChat.isOpen, isMobile, mode]);

  useEffect(() => {
    if (!aiChat.isOpen || !isMobile) return;
    const token = crypto.randomUUID();
    history.pushState({ ...history.state, uniseqChat: token }, "");
    function back() {
      setAiSplitRequested(false);
      setAiChat((current) => ({ ...current, isOpen: false }));
    }
    window.addEventListener("popstate", back);
    return () => {
      window.removeEventListener("popstate", back);
      if (history.state?.uniseqChat === token) history.back();
    };
  }, [aiChat.isOpen, isMobile]);

  const [windowIsMaximized, setWindowIsMaximized] = useState(false);
  const startupSyncRootRef = useRef(null);
  const [showDesktopWindowControls] = useState(() => {
    try {
      const p = platform();
      return p !== "android" && p !== "ios";
    } catch {
      return true;
    }
  });
  const [sidebarWidth, setSidebarWidth] = useState(() => {
    const stored = Number(localStorage.getItem(SIDEBAR_WIDTH_STORAGE_KEY));
    if (!Number.isFinite(stored)) {
      return null;
    }
    return Math.max(SIDEBAR_MIN_WIDTH_PX, stored);
  });
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => isMobile || localStorage.getItem(SIDEBAR_COLLAPSED_STORAGE_KEY) === "true",
  );
  useMobilePanelSwipe(aiWorkspaceBodyRef, {
    enabled: isMobile && mode === "workspace" && Boolean(workspace) && !modal && !isKeyboardVisible && !dragState?.active,
    sidebarOpen: !sidebarCollapsed,
    chatOpen: aiChat.isOpen,
    onSwipe(panel, open) {
      if (panel === "sidebar") {
        handleSetSidebarCollapsed(!open);
      } else if (open) {
        void handleOpenAiChat();
      } else {
        handleCloseAiChat();
      }
    },
  });
  const dragLongPressTimerRef = useRef(null);
  const dragHoverExpandTimerRef = useRef(null);
  const suppressPageClickRef = useRef(false);
  const editorTitleInputRef = useRef(null);
  const pageEditorFocusRef = useRef(null);
  const selectedPageTextRef = useRef(selectedPageText);
  selectedPageTextRef.current = selectedPageText;
  const selectedPageRevisionRef = useRef(selectedPageRevision);
  selectedPageRevisionRef.current = selectedPageRevision;
  const loadedPageIdRef = useRef(loadedPageId);
  loadedPageIdRef.current = loadedPageId;
  const aiChatOpenSeqRef = useRef(0);
  const aiChatRequestRef = useRef("");
  const aiChatCompletionRef = useRef(null);
  const [syncedChat, setSyncedChat] = useState(null);
  const [sourceTarget, setSourceTarget] = useState(null);
  const noteNavigation = useMemo(() => ({
    target: sourceTarget,
    revealed(target, found) {
      setSourceTarget((pending) => pending === target ? null : pending);
      if (!found) showNotice("The note changed. Reopen the citation to try again.", "ai_source_changed");
    },
  }), [sourceTarget]);

  const mobileViewportStyle = useMemo(() => (
    isMobile
      ? {
        "--mobile-visible-height": `${visibleViewportHeight}px`,
        "--mobile-keyboard-height": `${keyboardHeight}px`,
      }
      : undefined
  ), [isMobile, keyboardHeight, visibleViewportHeight]);

  const isIos = useMemo(() =>
    /iPad|iPhone|iPod/.test(navigator.userAgent) ||
    (navigator.maxTouchPoints > 1 && /Mac/.test(navigator.userAgent)),
    []);

  const regularPages = useMemo(() => pages.filter((page) => readStreamName(page.location) === null), [pages]);
  const pageTree = useMemo(() => buildPageTree(regularPages, pageOrderByParent), [regularPages, pageOrderByParent]);
  const regularPagesById = useMemo(() => new Map(regularPages.map((page) => [page.page_id, page])), [regularPages]);
  const pagesById = useMemo(() => new Map(pages.map((page) => [page.page_id, page])), [pages]);
  const selection = selectionHistoryState.entries[selectionHistoryState.index] ?? defaultStreamSelection();
  useLayoutEffect(() => {
    setSourceTarget((target) => target && target.root === workspaceRoot &&
      areSelectionsEqual(target.selection, selection) ? target : null);
  }, [selection, workspaceRoot]);
  const selectedPageId = selection.kind === "page" ? selection.pageId : "";
  const selectedPageIdRef = useRef(selectedPageId);
  selectedPageIdRef.current = selectedPageId;
  const streamSelection = selection.kind === "page" ? null : selection;
  const selectedStreamDate = readSelectedStreamDate(selection, lastStreamDate);
  const orderedStreamNames = useMemo(
    () => orderStreamNamesForDisplay(streamNames, streamOrder),
    [streamNames, streamOrder],
  );
  const dualStreamNames = useMemo(
    () => readDualStreamNames(streamNames, streamOrder),
    [streamNames, streamOrder],
  );
  const loadedPage = pages.find((page) => page.page_id === loadedPageId) ?? null;
  const loadedPageIsRegular = loadedPage ? readStreamName(loadedPage.location) === null : false;

  const streamPagesByDate = useMemo(() => {
    const map = new Map();
    for (const page of pages) {
      const sName = readStreamName(page.location);
      if (!sName) continue;
      const dName = pageLeafName(page.page_id);
      const set = map.get(dName) ?? new Set();
      set.add(sName);
      map.set(dName, set);
    }
    return map;
  }, [pages]);
  const createDisabled =
    busyAction === "create" ||
    !createState.parentPath ||
    !createState.folderName.trim();

  function renamedPageIdForTitle(pageId, newTitle) {
    const prefix = pageId.lastIndexOf("/");
    return prefix >= 0
      ? pageId.slice(0, prefix + 1) + newTitle
      : "pages:" + newTitle;
  }

  function areSelectionsEqual(left, right) {
    if (!left || !right || left.kind !== right.kind) {
      return false;
    }

    if (left.kind === "page") {
      return left.pageId === right.pageId;
    }

    if (left.kind === "stream_dual") {
      return left.dateName === right.dateName;
    }

    return left.streamName === right.streamName && left.dateName === right.dateName;
  }

  function resetSelectionHistory(nextSelection, rootPath = null) {
    setSelectionHistoryState({
      rootPath,
      entries: [nextSelection],
      index: 0,
    });
  }

  function pushSelection(nextSelection) {
    setSelectionHistoryState((current) => {
      const currentSelection = current.entries[current.index] ?? defaultStreamSelection();
      if (areSelectionsEqual(currentSelection, nextSelection)) {
        return current;
      }

      const entries = current.entries.slice(0, current.index + 1);
      entries.push(nextSelection);
      return {
        ...current,
        entries,
        index: entries.length - 1,
      };
    });
  }

  function replaceSelection(nextSelectionOrUpdater) {
    setSelectionHistoryState((current) => {
      const currentSelection = current.entries[current.index] ?? defaultStreamSelection();
      const nextSelection = typeof nextSelectionOrUpdater === "function"
        ? nextSelectionOrUpdater(currentSelection)
        : nextSelectionOrUpdater;
      if (!nextSelection || areSelectionsEqual(currentSelection, nextSelection)) {
        return current;
      }

      const entries = [...current.entries];
      entries[current.index] = nextSelection;
      return {
        ...current,
        entries,
        index: current.index,
      };
    });
  }

  function transformSelectionHistory(transformSelection, fallbackSelection = defaultStreamSelection()) {
    setSelectionHistoryState((current) => {
      const entries = [];
      let index = 0;

      current.entries.forEach((entry, entryIndex) => {
        const nextEntry = transformSelection(entry, entryIndex, current.index);
        if (!nextEntry) {
          return;
        }

        if (entries.length > 0 && areSelectionsEqual(entries[entries.length - 1], nextEntry)) {
          if (entryIndex <= current.index) {
            index = entries.length - 1;
          }
          return;
        }

        entries.push(nextEntry);
        if (entryIndex <= current.index) {
          index = entries.length - 1;
        }
      });

      if (entries.length === 0) {
        return {
          ...current,
          entries: [fallbackSelection],
          index: 0,
        };
      }

      return {
        ...current,
        entries,
        index: Math.min(Math.max(index, 0), entries.length - 1),
      };
    });
  }

  function remapPageSelectionEntry(entry, sourcePageId, targetPageId) {
    if (entry.kind !== "page") {
      return entry;
    }

    return {
      kind: "page",
      pageId: remapSubtreePageId(entry.pageId, sourcePageId, targetPageId),
    };
  }

  function removePageSelectionEntry(entry, removedPageId) {
    if (entry.kind === "page" && isPageInSubtree(entry.pageId, removedPageId)) {
      return null;
    }

    return entry;
  }

  function remapStreamSelectionEntry(entry, sourceStreamName, targetStreamName) {
    if (entry.kind !== "stream_single" || entry.streamName !== sourceStreamName) {
      return entry;
    }

    return {
      ...entry,
      streamName: targetStreamName,
    };
  }

  function replaceDeletedStreamSelectionEntry(entry, streamName) {
    if (entry.kind !== "stream_single" || entry.streamName !== streamName) {
      return entry;
    }

    return {
      kind: "stream_dual",
      dateName: entry.dateName,
    };
  }

  function replaceDeletedStreamPageSelectionEntry(entry, deletedStreamPage) {
    if (
      entry.kind !== "stream_single"
      || !deletedStreamPage
      || entry.streamName !== deletedStreamPage.streamName
      || entry.dateName !== deletedStreamPage.dateName
    ) {
      return entry;
    }

    return {
      kind: "stream_dual",
      dateName: entry.dateName,
    };
  }

  function applyDeletedPageIds(deletedPageIds) {
    if (!Array.isArray(deletedPageIds) || deletedPageIds.length === 0) {
      return;
    }

    const regularPageIds = deletedPageIds.filter((pageId) => typeof pageId === "string" && !pageId.startsWith("stream:"));
    const deletedStreamPages = deletedPageIds
      .map(parseStreamPageId)
      .filter(Boolean);
    const fallbackSelection = regularPageIds.length > 0
      ? { kind: "page", pageId: "" }
      : defaultStreamSelection();

    if (regularPageIds.length > 0) {
      setPageOrderByParent((current) => regularPageIds.reduce(
        (next, pageId) => removePageOrderEntries(next, pageId),
        current,
      ));
    }

    transformSelectionHistory((entry) => {
      let nextEntry = entry;

      for (const pageId of regularPageIds) {
        nextEntry = removePageSelectionEntry(nextEntry, pageId);
        if (!nextEntry) {
          return null;
        }
      }

      for (const deletedStreamPage of deletedStreamPages) {
        nextEntry = replaceDeletedStreamPageSelectionEntry(nextEntry, deletedStreamPage);
      }

      return nextEntry;
    }, fallbackSelection);

    const selectedPageWasDeleted = regularPageIds.some((pageId) => isPageInSubtree(selectedPageId, pageId));
    const loadedPageWasDeleted = deletedPageIds.includes(loadedPageId)
      || regularPageIds.some((pageId) => isPageInSubtree(loadedPageId, pageId));

    if (selectedPageWasDeleted || loadedPageWasDeleted) {
      setSelectedPageText("");
      setSelectedPageRevision(null);
    }
    if (loadedPageWasDeleted) {
      setLoadedPageId(null);
    }
  }

  function handleNavigateBack() {
    if (aiChat.isOpen && !aiSplit) handleCloseAiChat();
    setSelectionHistoryState((current) => (
      current.index === 0
        ? current
        : { ...current, index: current.index - 1 }
    ));
    setActionError(null);
  }

  function handleNavigateForward() {
    if (aiChat.isOpen && !aiSplit) handleCloseAiChat();
    setSelectionHistoryState((current) => (
      current.index >= current.entries.length - 1
        ? current
        : { ...current, index: current.index + 1 }
    ));
    setActionError(null);
  }

  async function refreshAiChatSessions() {
    const seq = ++aiHistoryRequestRef.current;
    setAiHistoryState("loading");
    try {
      const sessions = await invoke("list_ai_chat_sessions");
      if (seq !== aiHistoryRequestRef.current) return;
      setAiHistoryState("ready");
      setAiChat((current) => ({
        ...current,
        sessions: Array.isArray(sessions) ? sessions : [],
      }));
    } catch {
      if (seq === aiHistoryRequestRef.current) setAiHistoryState("error");
    }
  }

  function markSyncedChat(id) {
    if (id === aiChat.sessionId && !aiChat.isPrivate) setSyncedChat({ id, workspaceRoot });
  }

  useEffect(() => {
    if (mode !== "workspace" || !workspaceRoot) return;
    let active = true;
    let timer;
    const subscription = listen("ai-session-changed", ({ payload: [root, id] }) => {
      if (!active || root !== workspaceRoot.replaceAll("\\", "/")) return;
      markSyncedChat(id);
      // A single pull can deliver many sessions.
      clearTimeout(timer);
      timer = setTimeout(refreshAiChatSessions, 150);
    });
    return () => {
      active = false;
      clearTimeout(timer);
      void subscription.then((stop) => stop(), () => {});
    };
  }, [mode, workspaceRoot, aiChat.sessionId, aiChat.isPrivate]);

  useEffect(() => {
    if (!syncedChat || aiChat.sending || aiChat.loadingSession) return;
    const { id } = syncedChat;
    if (aiChat.isPrivate || syncedChat.workspaceRoot !== workspaceRoot || id !== aiChat.sessionId) {
      setSyncedChat(null);
      return;
    }
    let active = true;
    const seq = aiChatOpenSeqRef.current;
    const apply = (session) => {
      if (active && seq === aiChatOpenSeqRef.current) {
        setAiChat((current) => applySyncedAiChatSession(current, id, session));
      }
    };
    invoke("get_ai_chat_session", { sessionId: id, refreshOnly: true })
      .then(apply, (error) => {
        if (error?.code === "ai_chat_session_missing") apply(null);
        else if (active) setActionError(normalizeError(error));
      })
      .finally(() => { if (active) setSyncedChat(null); });
    return () => { active = false; };
  }, [syncedChat, workspaceRoot, aiChat.sessionId, aiChat.isPrivate, aiChat.sending, aiChat.loadingSession]);

  function handleCloseAiChat() {
    setAiSplitRequested(false);
    setAiChat((current) => ({ ...current, isOpen: false }));
  }

  function handleSetSidebarCollapsed(collapsed) {
    setSidebarCollapsed(collapsed);
    if (collapsed) setMenuOpen(false);
  }

  async function handleStopAiChat() {
    const requestId = aiChatRequestRef.current;
    if (!requestId) return;
    setAiChat((current) => ({ ...current, stopping: true }));
    try {
      await invoke("stop_ai_chat", { requestId });
    } catch (error) {
      setAiChat((current) => ({ ...current, stopping: false, error: formatError(normalizeError(error)) }));
    }
  }

  async function handleAiChatApiKeyChange(apiKey) {
    await saveAiChatApiKey(invoke, localStorage, apiKey);
    const savedKey = apiKey.trim();
    if (savedKey !== aiChat.apiKey) {
      aiChatModelRequestRef.current = null;
      cacheAiChatModels(localStorage, null);
      setAiChatModels(null);
      setAiChatModelError("");
    }
    setAiChatKeyError("");
    setAiChat((current) => ({
      ...current,
      apiKey: savedKey,
      error: "",
    }));
  }

  function handleAiChatModelChange(model) {
    const normalizedModel = normalizeAiChatModel(model);
    persistAiChatModel(normalizedModel);
    setAiChat((current) => ({
      ...current,
      model: normalizedModel,
    }));
  }

  async function startAiChatSession(privateMode = false, scope = null, preserveDraft = false) {
    if (!workspace || aiChatRequestRef.current) return;
    const contextSpec = scope ?? buildAiChatContextSpec(selection, dualStreamNames);
    const navigationContextSpec = buildAiChatContextSpec(selection, dualStreamNames);
    if (!contextSpec) {
      return;
    }

    const previousSessionId = aiChat.sessionId;
    const seq = ++aiChatOpenSeqRef.current;
    setAiChat((current) => ({
      ...createOpeningAiChatState(isMobile, current.apiKey, current.model),
      contextSpec,
      navigationContextSpec,
      isPrivate: privateMode,
      sessions: current.sessions,
      draft: preserveDraft ? current.draft : "",
    }));
    try {
      const openedSession = await invoke("open_ai_chat_session", {
        root: workspace.root_path.replaceAll("\\", "/"),
        contextSpec,
        privateMode,
      });
      if (seq !== aiChatOpenSeqRef.current) {
        return;
      }
      setAiChat((current) => ({
        ...applyOpenedAiChatSession(openedSession, isMobile, current.apiKey, current.model),
        navigationContextSpec,
        isOpen: current.isOpen,
        sessions: current.sessions,
        draft: preserveDraft ? current.draft : "",
      }));
      if (!privateMode && previousSessionId) {
        void refreshAiChatSessions();
      }
    } catch (error) {
      if (seq !== aiChatOpenSeqRef.current) {
        return;
      }
      setAiChat((current) => ({
        ...current,
        loadingSession: false,
        error: formatError(normalizeError(error)),
      }));
    }
  }

  async function handleOpenAiChat() {
    if (isMobile) handleSetSidebarCollapsed(true);
    if (isMobile && (aiChat.contextSpec || aiChat.sessionId)) {
      setAiChat((current) => ({ ...current, isOpen: true }));
      return;
    }
    if (shouldStartAiChatForSelection(aiChat, selection, dualStreamNames)) {
      if (aiChatRequestRef.current) {
        setAiChat((current) => ({ ...current, isOpen: true, loadingSession: true }));
        const completion = aiChatCompletionRef.current;
        await handleStopAiChat();
        await completion;
      }
      await startAiChatSession(false);
      return;
    }
    if (aiChat.loadingSession) {
      setAiChat((current) => ({ ...current, isOpen: true }));
      return;
    }
    if (aiChat.contextSpec || aiChat.sessionId || aiChat.messages.length > 0 || aiChat.previewSummary) {
      setAiChat((current) => reopenAiChatState(current, isMobile));
      return;
    }
    await startAiChatSession(false);
  }

  useLayoutEffect(() => {
    // Follow navigation only before the first turn. An explicit dropdown choice
    // stays selected until the main panel moves to a different scope.
    if (
      aiChat.isOpen &&
      !aiChat.loadingSession &&
      !aiChat.sending &&
      aiChat.messages.length === 0 &&
      shouldStartAiChatForSelection(aiChat, selection, dualStreamNames)
    ) {
      void startAiChatSession(aiChat.isPrivate, null, true);
    }
  }, [
    selection,
    dualStreamNames,
    aiChat.isOpen,
    aiChat.loadingSession,
    aiChat.sending,
    aiChat.messages.length,
    aiChat.navigationContextSpec,
    aiChat.contextSpec,
    aiChat.isPrivate,
  ]);

  async function handleNewAiChat(scope, preserveDraft = false) {
    await startAiChatSession(false, scope, preserveDraft);
  }

  async function handleNewPrivateAiChat(scope, preserveDraft = false) {
    await startAiChatSession(true, scope, preserveDraft);
  }

  async function handleSelectAiChatSession(sessionId) {
    const reloading = sessionId === aiChat.sessionId;
    if (!sessionId || (reloading && !aiChat.error) || aiChat.loadingSession || aiChatRequestRef.current) {
      return;
    }
    const seq = ++aiChatOpenSeqRef.current;
    setAiChat((current) => ({
      ...current,
      loadingSession: true,
      error: "",
    }));
    try {
      const session = await invoke("get_ai_chat_session", { sessionId });
      if (seq !== aiChatOpenSeqRef.current) {
        return;
      }
      setAiChat((current) => ({
        ...applyLoadedAiChatSession(session, current, isMobile, current.apiKey, current.model),
        draft: reloading ? current.draft || current.retryMessage : "",
        navigationContextSpec: buildAiChatContextSpec(selection, dualStreamNames),
        isOpen: current.isOpen,
      }));
      void refreshAiChatSessions();
    } catch (error) {
      if (seq !== aiChatOpenSeqRef.current) {
        return;
      }
      setAiChat((current) => ({
        ...current,
        loadingSession: false,
        error: formatError(normalizeError(error)),
      }));
    }
  }

  async function handleDeleteAiChatSession(sessionId) {
    if (!sessionId || aiChat.loadingSession || aiChatRequestRef.current) {
      return;
    }
    const isDeletingActiveSession = sessionId === aiChat.sessionId && !aiChat.isPrivate;
    if (isDeletingActiveSession) {
      aiChatOpenSeqRef.current += 1;
    }

    try {
      await invoke("delete_ai_chat_session", { sessionId });
      await refreshAiChatSessions();
      if (isDeletingActiveSession) {
        setAiChat((current) => ({
          ...createClosedAiChatState(current.apiKey, current.model),
          sessions: current.sessions.filter((session) => session.session_id !== sessionId),
        }));
        await startAiChatSession(false);
      }
    } catch (error) {
      setAiChat((current) => ({
        ...current,
        error: formatError(normalizeError(error)),
      }));
    }
  }

  async function handleOpenAiSource(source) {
    const session = workspaceSessionRef.current;
    const seq = aiChatOpenSeqRef.current;
    const next = selectionForPageId(source.page_id);
    if (!next) return;
    const locked = isDiaryStream(next.streamName) && diaryPrivacy.diaryBlurEnabled;
    if (locked) {
      setAiChat((current) => ({ ...current, navigationContextSpec: buildAiChatContextSpec(next) }));
      handleNavigateToPageId(source.page_id);
      return;
    }
    try {
      const passage = await invoke("resolve_ai_source", { root: workspaceRoot.replaceAll("\\", "/"), source });
      if (session !== workspaceSessionRef.current || seq !== aiChatOpenSeqRef.current) return;
      if (!passage) {
        showNotice("This passage changed, was removed, or appears more than once.", "ai_source_missing");
        return;
      }
      setSourceTarget({ root: workspaceRoot, pageId: source.page_id, selection: next, passage });
      // Reopening the panel after a citation should return to this chat, even
      // when the cited note is outside the original page's subtree.
      setAiChat((current) => ({ ...current, navigationContextSpec: buildAiChatContextSpec(next) }));
      handleNavigateToPageId(source.page_id);
    } catch (error) {
      if (session === workspaceSessionRef.current) setActionError(normalizeError(error));
    }
  }

  async function handleSubmitAiChat(event, retry = false) {
    event?.preventDefault();
    const latestUserMessage = retry ? aiChat.retryMessage : aiChat.draft.trim();
    if (!latestUserMessage || aiChat.loadingSession || aiChatRequestRef.current
      || (!aiChat.sessionId && !aiChat.contextSpec)) return;
    const apiKey = aiChat.apiKey.trim();
    if (!apiKey) {
      setAiChat((current) => ({ ...current, error: "Enter your OpenAI API key first." }));
      return;
    }
    if (!aiChatModel) return;
    const requestId = crypto.randomUUID();
    const requestSeq = aiChatOpenSeqRef.current;
    aiChatRequestRef.current = requestId;
    let finishResponse;
    const completion = new Promise((resolve) => { finishResponse = resolve; });
    aiChatCompletionRef.current = completion;
    setAiChat((current) => beginAiChatResponse(current, latestUserMessage, requestId, retry));
    let unlisten;
    let deltaBuffer = "";
    let flushTimer;
    function flushDeltas() {
      clearTimeout(flushTimer);
      flushTimer = undefined;
      if (!deltaBuffer) return;
      const delta = deltaBuffer;
      deltaBuffer = "";
      setAiChat((current) => appendAiChatDelta(current, requestId, delta));
    }
    try {
      // Register before sending so the first delta cannot be missed.
      unlisten = await listen("ai-chat-delta", ({ payload }) => {
        if (payload.request_id !== requestId) return;
        if (!payload.delta) {
          setAiChat((current) => appendAiChatDelta(current, requestId, ""));
          return;
        }
        deltaBuffer += payload.delta;
        // Update at most once per frame pair instead of re-rendering the workspace per token.
        if (!flushTimer) flushTimer = setTimeout(flushDeltas, 32);
      });
      if (requestSeq !== aiChatOpenSeqRef.current) return;
      const response = await invoke("ai_chat", {
        requestId,
        sessionId: aiChat.sessionId,
        contextSpec: aiChat.contextSpec,
        root: workspaceRoot.replaceAll("\\", "/"),
        latestUserMessage,
        apiKey,
        model: aiChatModel,
        privateMode: aiChat.isPrivate,
      });
      flushDeltas();
      setAiChat((current) => {
        if (requestSeq !== aiChatOpenSeqRef.current || current.requestId !== requestId) return current;
        const session = response.session;
        return {
          ...current,
          sessionId: session.session_id,
          sessionTitle: session.title ?? current.sessionTitle,
          isPrivate: Boolean(session.is_private),
          contextSpec: session.context_spec ?? current.contextSpec,
          previewSummary: session.preview_summary ?? current.previewSummary,
          truncated: Boolean(session.truncated),
          messages: session.messages,
          sources: session.sources ?? [],
          sending: false,
          stopping: false,
          requestId: "",
          retryMessage: "",
          retryFromIndex: null,
          responseStatus: response.stopped ? "Response stopped" : "",
          error: "",
        };
      });
      void refreshAiChatSessions();
    } catch (error) {
      flushDeltas();
      setAiChat((current) => {
        if (requestSeq !== aiChatOpenSeqRef.current || current.requestId !== requestId) return current;
        return {
          ...current,
          sending: false,
          stopping: false,
          requestId: "",
          responseStatus: "Response interrupted",
          error: formatError(normalizeError(error)),
        };
      });
    } finally {
      clearTimeout(flushTimer);
      unlisten?.();
      if (aiChatRequestRef.current === requestId) aiChatRequestRef.current = "";
      if (aiChatCompletionRef.current === completion) aiChatCompletionRef.current = null;
      finishResponse();
    }
  }

  async function handleSaveAiChatNote({ content, title, parentPageId }) {
    const pageId = parentPageId ? `${parentPageId}/${title.trim()}` : `pages:${title.trim()}`;
    try {
      await invoke("save_ai_chat_note", { pageId, text: content });
      await loadWorkspaceLists();
      return pageId;
    } catch (error) {
      throw new Error(formatError(normalizeError(error)));
    }
  }

  function renderWindowControls({
    showWorkspaceControls = true,
    showAiToggle = false,
    nativeButtons = showDesktopWindowControls,
  } = {}) {
    const canNavigateBack = selectionHistoryState.index > 0;
    const canNavigateForward = selectionHistoryState.index < selectionHistoryState.entries.length - 1;

    return (
      <div className="window-controls" data-no-window-drag="true">
        {showWorkspaceControls ? (
          <>
            {workspace && syncConflicts.length === 0 && startupSyncError ? (
              <WorkspaceSyncRetry
                store={workspaceSyncProgress}
                error={startupSyncError}
                foregroundSync={foregroundSync}
                onRetry={() => void handleSyncNow()}
              />
            ) : null}
            {streamSelection ? (
              <button
                className="window-control-button window-control-button--toggle"
                type="button"
                aria-pressed={!hideEmptyStreamDates}
                aria-label="Show empty dates"
                title={hideEmptyStreamDates ? "Show empty dates" : "Hide empty dates"}
                onClick={() => setHideEmptyStreamDates((enabled) => !enabled)}
              >
                {hideEmptyStreamDates ? <WindowEyeClosedIcon /> : <WindowEyeOpenIcon />}
                <span className="window-control-button-label">Empty</span>
              </button>
            ) : null}
            {(canNavigateBack || canNavigateForward) && (
              <div className="note-navigation">
                <button
                  className="window-control-button"
                  type="button"
                  aria-label="Go back"
                  title="Go back"
                  disabled={!canNavigateBack}
                  onClick={handleNavigateBack}
                >
                  <WindowBackIcon />
                </button>
                <button
                  className="window-control-button"
                  type="button"
                  aria-label="Go forward"
                  title="Go forward"
                  disabled={!canNavigateForward}
                  onClick={handleNavigateForward}
                >
                  <WindowForwardIcon />
                </button>
              </div>
            )}
          </>
        ) : null}
        {showAiToggle && (
          <button
            className={`window-control-button${aiChat.isOpen ? " window-control-button--active" : ""}`}
            type="button"
            aria-label={aiChat.isOpen ? "Close AI chat" : "Open AI chat"}
            title={aiChat.isOpen ? "Back to notes" : "Open AI chat"}
            aria-expanded={aiChat.isOpen}
            aria-controls={aiChat.isOpen ? "ai-chat-panel" : undefined}
            onClick={() => aiChat.isOpen ? handleCloseAiChat() : void handleOpenAiChat()}
          >
            <WindowAiIcon open={aiChat.isOpen} />
          </button>
        )}
        {nativeButtons ? (
          <>
            <button className="window-control-button" type="button" aria-label="Minimize window" onClick={handleMinimizeWindow}>
              <WindowMinimizeIcon />
            </button>
            <button className="window-control-button" type="button" aria-label={windowIsMaximized ? "Restore window" : "Maximize window"} onClick={handleToggleMaximizeWindow}>
              {windowIsMaximized ? <WindowRestoreIcon /> : <WindowMaximizeIcon />}
            </button>
            <button className="window-control-button window-control-button--close" type="button" aria-label="Close window" onClick={handleCloseWindow}>
              <WindowCloseIcon />
            </button>
          </>
        ) : null}
      </div>
    );
  }

  function handleSyncControlClick() {
    if (!syncStatus?.sync_root_url || !syncStatus?.enabled) {
      openSyncSetupModal();
      return;
    }
    void handleSyncNow();
  }

  async function loadWorkspaceLists(commit = (update) => update()) {
    const workspaceSession = workspaceSessionRef.current;
    const [allPages, allStreamNames, order] = await Promise.all([
      invoke("all_pages"),
      invoke("all_streams"),
      invoke("page_order"),
    ]);
    if (workspaceSession !== workspaceSessionRef.current) return null;
    commit(() => {
      setPages(allPages);
      setStreamNames(allStreamNames);
      setPageOrderByParent(order.sibling_order_by_parent ?? {});
      setStreamOrder((current) => {
        const next = order.stream_order ?? [];
        return current.length === next.length && next.every((name, i) => name === current[i]) ? current : next;
      });
    });
    return { allPages, allStreamNames, streamOrder: order.stream_order };
  }

  function openSearchResult(result) {
    handleNavigateToPageId(result.page_id);
    closeModal();
  }

  async function restoreLegacyStreamOrder(rootPath, lists) {
    if (lists.streamOrder != null) return;
    let saved;
    try {
      saved = JSON.parse(localStorage.getItem(`${STREAM_ORDER_STORAGE_KEY_PREFIX}${rootPath}`));
    } catch {
      return;
    }
    if (!Array.isArray(saved) || !saved.length) return;
    const order = orderStreamNamesForDisplay(lists.allStreamNames, saved);
    const defaults = orderStreamNamesForDisplay(lists.allStreamNames);
    // The old app stored even the default order. Only migrate custom choices.
    if (order.some((name, index) => name !== defaults[index])) {
      await handleReorderStreams(order, rootPath, true);
    }
  }

  const loadPageContentSeqRef = useRef(0);

  async function loadPageContent(pageId, commit = (update) => update()) {
    if (!pageId) {
      setSelectedPageText("");
      setSelectedPageRevision(null);
      setReferenceResult(null);
      return;
    }

    const seq = ++loadPageContentSeqRef.current;
    const { text, revision } = await invoke("page_content", { pageId });
    if (seq === loadPageContentSeqRef.current) {
      commit(() => {
        const snapshotChanged = (
          loadedPageIdRef.current !== pageId
          || selectedPageTextRef.current !== text
          || !sameRevision(selectedPageRevisionRef.current, revision)
        );
        if (snapshotChanged) {
          setSelectedPageText(text);
          setSelectedPageRevision(revision);
        }
        setLoadedPageId(pageId);
      });
    }
  }

  const loadLinkedRefsSeqRef = useRef(0);

  async function loadPageLinkedRefs(pageId, commit = (update) => update()) {
    if (!pageId) {
      setReferenceResult(null);
      return;
    }

    const seq = ++loadLinkedRefsSeqRef.current;
    try {
      const entries = await invoke("page_linked_refs", { pageId });
      if (seq === loadLinkedRefsSeqRef.current) {
        commit(() => setReferenceResult({ pageId, entries }));
      }
    } catch (error) {
      if (seq === loadLinkedRefsSeqRef.current) {
        commit(() => setReferenceResult(previous =>
          previous?.pageId === pageId ? previous : { pageId, failed: true }
        ));
      }
      throw error;
    }
  }

  refreshSyncedFileRef.current = async ({ root, page_id: pageId }) => {
    if (workspace?.root_path.replaceAll("\\", "/") !== root) return;
    const currentPageId = loadedPageIdRef.current;
    if (!currentPageId) return;
    if (currentPageId === pageId) {
      try {
        await loadPageContent(pageId, flushSync);
      } catch (error) {
        if (error?.code !== "missing_page") throw error;
        if (loadedPageIdRef.current === pageId) {
          flushSync(() => {
            transformSelectionHistory(
              (entry, index, currentIndex) => index === currentIndex
                ? defaultStreamSelection()
                : removePageSelectionEntry(entry, pageId),
              defaultStreamSelection(),
            );
            setSelectedPageText("");
            setSelectedPageRevision(null);
            setReferenceResult(null);
            setLoadedPageId(null);
            showNotice("The page was deleted during sync.", "synced_page_removed");
          });
        }
        return;
      }
    }
    if (loadedPageIdRef.current === currentPageId && (
      currentPageId === pageId || linkedRefs.some((entry) => entry.source_page_id === pageId)
    )) await loadPageLinkedRefs(currentPageId, flushSync);
  };

  function showNotice(message, code = "linked_refs_notice") {
    setNotice({
      id: Date.now(),
      code,
      message,
    });
  }

  async function handleEditorConflict() {
    if (!loadedPageId) return;
    await loadPageContent(loadedPageId).catch(() => { });
    setNotice({
      id: Date.now(),
      code: "stale_page_reload",
      message: "Page changed while the editor was open. Reloaded the latest content.",
    });
  }

  function handlePagePersisted(updated, meta) {
    if (meta?.applyText !== false) {
      setSelectedPageText((current) => (current === updated.text ? current : updated.text));
    }
    setSelectedPageRevision((current) => (sameRevision(current, updated.revision) ? current : updated.revision));
    if (loadedPageIdRef.current) {
      void loadPageLinkedRefs(loadedPageIdRef.current).catch(() => { });
    }
  }

  function setActiveWorkspace(nextWorkspace) {
    workspaceSessionRef.current += 1;
    loadPageContentSeqRef.current += 1;
    loadLinkedRefsSeqRef.current += 1;
    setWorkspace(nextWorkspace);
    setExpandedPageIds(readExpandedPageIds(nextWorkspace?.root_path));
  }

  async function openWorkspaceRoot(rootPath, options) {
    const openedWorkspace = await invoke("open_workspace", { rootPath });
    return activateOpenedWorkspace(openedWorkspace, options);
  }

  async function activateOpenedWorkspace(openedWorkspace, { showStartupSyncStatus = false } = {}) {
    setActiveWorkspace(openedWorkspace);
    const workspaceSession = workspaceSessionRef.current;
    setStreamReloads(EMPTY_STREAM_RELOADS);
    setSelectedPageText("");
    setSelectedPageRevision(null);
    setReferenceResult(null);
    setLoadedPageId(null);
    const lists = await loadWorkspaceLists();
    if (!lists) return false;
    await restoreLegacyStreamOrder(openedWorkspace.root_path, lists);
    if (workspaceSession !== workspaceSessionRef.current) return false;
    const status = await invoke("sync_status").catch(() => null);
    if (workspaceSession !== workspaceSessionRef.current) return false;
    setSyncStatus(status);
    const navigation = readWorkspaceNavigation(
      localStorage, openedWorkspace.root_path, lists.allPages, lists.allStreamNames, defaultStreamSelection(),
    );
    resetSelectionHistory(navigation.selection, openedWorkspace.root_path);
    setLastStreamDate(navigation.lastStreamDate);
    setStartupError(null);
    if (showStartupSyncStatus) {
      if (status?.enabled && startupSyncRootRef.current) {
        setForegroundSync("startup");
      } else {
        startupSyncRootRef.current = null;
      }
    }
    setMode("workspace");
    return true;
  }

  async function loadSyncStatus() {
    const status = await invoke("sync_status");
    setSyncStatus(status);
    return status;
  }

  async function handleOpenDefaultWorkspace() {
    setBusyAction("open");
    setActionError(null);

    try {
      const openedWorkspace = await invoke("open_or_create_default_workspace");
      await activateOpenedWorkspace(openedWorkspace);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleOpenIcloudWorkspace(event) {
    event.preventDefault();
    const name = icloudFolderName.trim();
    if (!name) return;
    setBusyAction("open-icloud");
    setActionError(null);
    try {
      const openedWorkspace = await invoke("open_icloud_workspace", { folderName: name });
      await activateOpenedWorkspace(openedWorkspace);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleOpenWorkspace() {
    setBusyAction("open");
    setActionError(null);

    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose an existing workspace folder",
      });
      if (!selected || Array.isArray(selected)) {
        return;
      }

      await openWorkspaceRoot(selected);
      setStartupError(null);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleChooseCreateParent() {
    setBusyAction("pick-parent");
    setActionError(null);

    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose where to create the new workspace folder",
      });
      if (!selected || Array.isArray(selected)) {
        return;
      }

      setCreateState((current) => ({
        ...current,
        parentPath: selected,
      }));
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleChooseRemoteLocalParent() {
    setBusyAction("pick-remote-parent");
    setActionError(null);

    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "Choose where to save the workspace locally",
      });
      if (!selected || Array.isArray(selected)) {
        return;
      }

      setRemoteLocalState((current) => ({
        ...current,
        parentPath: selected,
      }));
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleCreateWorkspace(event) {
    event.preventDefault();
    setBusyAction("create");
    setActionError(null);

    try {
      const openedWorkspace = await invoke("create_workspace", {
        parentPath: createState.parentPath,
        folderName: createState.folderName,
      });
      await activateOpenedWorkspace(openedWorkspace);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function openRemoteWorkspace(workspaceOverride = null, { resume = false } = {}) {
    const syncRootUrl = resume ? null : syncRootFromRemoteState(remoteState);
    if (remoteOpenRunningRef.current || (!resume && !syncRootUrl)) return false;
    remoteOpenRunningRef.current = true;
    retryRemoteOnReturnRef.current = false;
    setBusyAction("open-remote");
    setInitialPullProgress({
      operation: "initial_pull",
      phase: "listing",
      current: 0,
      total: 0,
      path: null,
      detail: resume ? "Resuming remote workspace download" : "Preparing remote workspace",
    });
    setActionError(null);

    try {
      await syncProgressListenerReadyRef.current;
      let openedWorkspace;
      if (resume) {
        openedWorkspace = await invoke("resume_remote_workspace");
        if (!openedWorkspace) return false;
      } else {
        const workspace = workspaceOverride ?? await ensureRemoteWorkspace();
        console.info("[uniseq] opening remote workspace", {
          syncRootUrl,
          workspaceId: workspace.id,
          workspaceName: workspace.name,
        });
        const localRootPath = showDesktopWindowControls && remoteLocalState.parentPath && remoteLocalState.folderName.trim()
          ? `${remoteLocalState.parentPath}/${remoteLocalState.folderName.trim()}`
          : null;
        openedWorkspace = await invoke("open_remote_workspace", {
          provider: remoteState.provider,
          syncRootUrl,
          remoteWorkspaceId: workspace.id,
          remoteWorkspaceName: workspace.name,
          authKind: syncAuthKindFromDiscovery(remoteState.authDiscovery),
          authToken: remoteState.authToken,
          refreshToken: remoteState.refreshToken || null,
          supabasePublishableKey: remoteState.provider === "uniseq" ? SUPABASE_PUBLISHABLE_KEY : null,
          localRootPath,
        });
      }
      return await activateOpenedWorkspace(openedWorkspace);
    } catch (error) {
      console.error("[uniseq] remote workspace open failed", error);
      setActionError(normalizeError(error));
    } finally {
      remoteOpenRunningRef.current = false;
      setInitialPullProgress(null);
      setBusyAction("");
    }
    if (retryRemoteOnReturnRef.current && !document.hidden) {
      return openRemoteWorkspace(null, { resume: true });
    }
    return false;
  }

  async function handleOpenRemoteWorkspace(event) {
    event.preventDefault();
    await openRemoteWorkspace();
  }

  async function loadRemoteWorkspaces() {
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    if (!syncRootUrl) return [];
    setBusyAction("list-remote-workspaces");
    setActionError(null);
    try {
      const discovery = await invoke("discover_sync_service", {
        provider: remoteState.provider,
        syncRootUrl,
      });
      const authKind = syncAuthKindFromDiscovery(discovery);
      setRemoteState((current) => ({
        ...current,
        authDiscovery: discovery,
        authLoadedRootUrl: syncRootUrl,
      }));
      if (authKind === "bearer" && !remoteState.authToken.trim()) {
        return [];
      }
      const workspaces = await invoke("list_remote_workspaces", {
        provider: remoteState.provider,
        syncRootUrl,
        authToken: remoteState.authToken,
      });
      const normalized = Array.isArray(workspaces) ? workspaces : [];
      setRemoteState((current) => ({
        ...current,
        workspaces: normalized,
        selectedWorkspaceId: retainRemoteWorkspaceSelection(normalized, current.selectedWorkspaceId),
        loadedRootUrl: syncRootUrl,
      }));
      return normalized;
    } catch (error) {
      setActionError(normalizeError(error));
      return [];
    } finally {
      setBusyAction("");
    }
  }

  async function ensureRemoteWorkspace(explicitWorkspaceName = "") {
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    const requestedWorkspaceName = explicitWorkspaceName.trim();
    const selection = resolveRemoteWorkspaceSelection({
      ...remoteState,
      selectedWorkspaceId: requestedWorkspaceName ? "__new__" : remoteState.selectedWorkspaceId,
      newWorkspaceName: requestedWorkspaceName || remoteState.newWorkspaceName,
    });
    if (selection.workspace) return selection.workspace;
    const workspaceName = selection.name;
    const created = await invoke("create_remote_workspace", {
      provider: remoteState.provider,
      syncRootUrl,
      workspaceName,
      authToken: remoteState.authToken,
    });
    setRemoteState((current) => {
      const remaining = current.workspaces.filter((workspace) => workspace.id !== created.id);
      return {
        ...current,
        workspaces: [...remaining, created],
        selectedWorkspaceId: created.id,
        newWorkspaceName: "",
        loadedRootUrl: syncRootUrl,
      };
    });
    return created;
  }

  async function handleCreateRemoteWorkspace() {
    const workspaceName = remoteState.newWorkspaceName.trim();
    if (!workspaceName) return;
    setBusyAction("create-remote-workspace");
    setActionError(null);
    try {
      await ensureRemoteWorkspace(workspaceName);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  function handleSelectRemoteWorkspace(workspace) {
    if (!workspace?.id || busyAction === "open-remote" || busyAction === "create-remote-workspace") {
      return;
    }
    setRemoteState((current) => ({
      ...current,
      selectedWorkspaceId: workspace.id,
      newWorkspaceName: "",
    }));
    if (modal?.type === "sync-setup") return;
    if (showDesktopWindowControls) {
      setRemoteLocalState((current) => ({
        ...current,
        folderName: current.folderName || workspace.name || workspace.id,
      }));
      setRemoteOpenStep("local-path");
      return;
    }
    void openRemoteWorkspace(workspace);
  }

  async function handleDeleteRemoteWorkspace(workspace) {
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    const workspaceId = workspace?.id?.trim() ?? "";
    const workspaceName = (workspace?.name || workspaceId).trim();
    if (!syncRootUrl || !workspaceId) return;
    if (!window.confirm(`Delete remote workspace "${workspaceName}"? This removes all remote files in it.`)) {
      return;
    }

    setBusyAction("delete-remote-workspace");
    setActionError(null);
    try {
      await invoke("delete_remote_workspace", {
        provider: remoteState.provider,
        syncRootUrl,
        workspaceId,
        authToken: remoteState.authToken,
      });
      setRemoteState((current) => {
        const workspaces = current.workspaces.filter((entry) => entry.id !== workspaceId);
        const selectedWorkspaceId = current.selectedWorkspaceId === workspaceId
          ? (workspaces[0]?.id ?? "")
          : current.selectedWorkspaceId;
        return {
          ...current,
          workspaces,
          selectedWorkspaceId,
          loadedRootUrl: syncRootUrl,
        };
      });
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleCloseWorkspace() {
    if (aiChatRequestRef.current) await invoke("stop_ai_chat", { requestId: aiChatRequestRef.current });
    aiChatOpenSeqRef.current += 1;
    handleCloseAiChat();
    await invoke("close_workspace");
    setActiveWorkspace(null);
    setPages([]);
    setPageOrderByParent({});
    setStreamNames([]);
    setStreamOrder([]);
    resetSelectionHistory(defaultStreamSelection());
    setLastStreamDate(todayDateName());
    setStreamReloads(EMPTY_STREAM_RELOADS);
    setSelectedPageText("");
    setSelectedPageRevision(null);
    setReferenceResult(null);
    setLoadedPageId(null);
    setSyncStatus(null);
    setSyncConflictDetail(null);
    setStartupError(null);
    setActionError(null);
    setDragState(null);
    setModal(null);
    setMode("onboarding");
  }

  async function refreshStreamWorkspace(forceReload = false) {
    try {
      const result = await invoke("refresh_stream_workspace", { olderThanDays: 7 });
      const removedPageIds = Array.isArray(result?.removed_page_ids) ? result.removed_page_ids : [];
      if (forceReload || removedPageIds.length > 0) {
        await loadWorkspaceLists();
      }
    } catch {
      // Stream refresh is best-effort and should not block navigation.
      if (forceReload) {
        await loadWorkspaceLists();
      }
    }
  }

  function handleSelectPage(pageId) {
    if (suppressPageClickRef.current) {
      suppressPageClickRef.current = false;
      return;
    }
    if (aiChat.isOpen && !aiSplit) handleCloseAiChat();
    pushSelection({ kind: "page", pageId });
    setActionError(null);
    if (isMobile) setSidebarCollapsed(true);
  }

  async function handleCreateStream(streamName) {
    try {
      await invoke("create_stream_page", { streamName, dateName: todayDateName() });
      await loadWorkspaceLists();
      handleSelectStreamSingle(streamName, todayDateName());
    } catch (error) {
      setActionError(normalizeError(error));
    }
  }

  async function handleDeleteStream(streamName) {
    try {
      await invoke("delete_stream", { streamName });
      transformSelectionHistory((entry) => replaceDeletedStreamSelectionEntry(entry, streamName));
      if (streamOrder.includes(streamName)) {
        await handleReorderStreams(orderedStreamNames.filter((name) => name !== streamName));
      }
      await loadWorkspaceLists();
      if (
        streamSelection?.kind === "stream_single" &&
        streamSelection.streamName === streamName
      ) {
        handleSelectStreamDual(selectedStreamDate);
      }
    } catch (error) {
      setActionError(normalizeError(error));
    }
  }

  async function handleReorderStreams(order, root = workspaceRoot, migrate = false) {
    const session = workspaceSessionRef.current;
    try {
      const saved = await invoke("set_stream_order", { root: root.replaceAll("\\", "/"), order, migrate });
      if (session === workspaceSessionRef.current) setStreamOrder(saved);
    } catch (error) {
      if (session === workspaceSessionRef.current) {
        if (migrate) setStreamOrder(order);
        setActionError(normalizeError(error));
      }
    }
  }

  function openNewPage() {
    setRenameValue("");
    setModal({ type: "new_page" });
  }

  async function handleCreatePage(title, parentPageId) {
    const trimmed = title.trim();
    if (!trimmed) return;
    const pageId = parentPageId ? `${parentPageId}/${trimmed}` : `pages:${trimmed}`;
    setBusyAction("create");
    setActionError(null);
    try {
      await invoke("create_page", { pageId });
      await loadWorkspaceLists();
      pushSelection({ kind: "page", pageId });
      closeModal();
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  function handleSelectStreamDual(dateName) {
    setLastStreamDate(dateName);
    if (aiChat.isOpen && !aiSplit) handleCloseAiChat();
    pushSelection({ kind: "stream_dual", dateName });
    setActionError(null);
    void refreshStreamWorkspace();
    if (isMobile) setSidebarCollapsed(true);
  }

  function handleSelectStreamSingle(streamName, dateName) {
    setLastStreamDate(dateName);
    if (aiChat.isOpen && !aiSplit) handleCloseAiChat();
    pushSelection({ kind: "stream_single", streamName, dateName });
    setActionError(null);
    void refreshStreamWorkspace();
    if (isMobile) setSidebarCollapsed(true);
  }

  function handleNavigateToPageId(pageId) {
    const nextSelection = selectionForPageId(pageId, pagesById.get(pageId)?.location ?? null);
    if (nextSelection?.kind === "stream_single") {
      handleSelectStreamSingle(nextSelection.streamName, nextSelection.dateName);
      return;
    }
    if (nextSelection?.kind === "page") {
      handleSelectPage(nextSelection.pageId);
    }
  }

  function handleTogglePageTree(pageId) {
    setExpandedPageIds((current) => ({
      ...current,
      [pageId]: !current[pageId],
    }));
  }

  function openRenameModal(pageId) {
    setPageMenuOpenId(null);
    setRenameValue(pageLeafName(pageId));
    setModal({ type: "rename", pageId });
  }

  function openRenameStreamModal(streamName) {
    setRenameValue(streamName);
    setModal({ type: "rename_stream", streamName });
  }

  function resetEditorRenameValue(page = loadedPage) {
    setEditorRenameValue(page ? page.title || pageLeafName(page.page_id) : "");
  }

  function openMoveModal(pageId) {
    setPageMenuOpenId(null);
    setMoveTarget("");
    setModal({ type: "move", pageId });
  }

  function openDeleteModal(pageId) {
    setPageMenuOpenId(null);
    setModal({ type: "delete", pageId });
  }

  async function openRemoveEmptyModal() {
    setMenuOpen(false);
    setActionError(null);
    setBusyAction("find-empty");
    try {
      const emptyPages = await invoke("find_empty_pages");
      setModal({
        type: "remove_empty",
        pages: Array.isArray(emptyPages) ? emptyPages : [],
      });
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  function closeModal() {
    if (resettingDiaryPin) return;
    setModal(null);
    setRenameValue("");
    setMoveTarget("");
    setSyncConflictDetail(null);
  }

  function openSyncSetupModal() {
    setSyncConflictDetail(null);
    setRemoteState((current) => {
      const nextProvider = syncStatus?.provider ?? current.provider;
      const nextSyncRootUrl = syncStatus?.sync_root_url ?? current.syncRootUrl;
      return {
        ...current,
        provider: nextProvider,
        uniseqAccount: nextProvider === "uniseq"
          ? uniseqAccountFromSyncRootUrl(nextSyncRootUrl) || current.uniseqAccount
          : current.uniseqAccount,
        syncRootUrl: nextProvider === "custom" ? nextSyncRootUrl : current.syncRootUrl,
        workspaces: syncStatus?.remote_workspace_id
          ? [{
            id: syncStatus.remote_workspace_id,
            name: syncStatus.remote_workspace_name ?? syncStatus.remote_workspace_id,
          }]
          : current.workspaces,
        selectedWorkspaceId: syncStatus?.remote_workspace_id ?? current.selectedWorkspaceId,
        loadedRootUrl: syncStatus?.sync_root_url ?? current.loadedRootUrl,
        authDiscovery: syncStatus?.auth
          ? { version: 1, auth: { type: syncStatus.auth.kind } }
          : current.authDiscovery,
        authLoadedRootUrl: syncStatus?.sync_root_url ?? current.authLoadedRootUrl,
      };
    });
    setMenuOpen(false);
    setModal({ type: "sync-setup" });
  }

  function openSyncConflictsModal() {
    setMenuOpen(false);
    setSyncConflictDetail(null);
    setModal({ type: "sync-conflicts" });
  }

  function openInfoModal() {
    setMenuOpen(false);
    setModal({ type: "info" });
  }

  async function handleConfigureSync(event) {
    event.preventDefault();
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    if (!syncRootUrl) return;
    const currentWorkspaceName = workspaceNameFromRootPath(workspace?.root_path);
    if (!currentWorkspaceName) {
      setActionError({ code: "invalid_workspace_name", message: "Current workspace name is unavailable." });
      return;
    }
    console.info("[uniseq-debug] handleConfigureSync start", {
      syncRootUrl,
      currentWorkspaceName,
    });
    setBusyAction("configure-sync");
    setActionError(null);
    try {
      const remoteWorkspace = await ensureRemoteWorkspace();
      console.info("[uniseq-debug] handleConfigureSync remote workspace ready", remoteWorkspace);
      const status = await invoke("configure_workspace_sync", {
        provider: remoteState.provider,
        syncRootUrl,
        remoteWorkspaceId: remoteWorkspace.id,
        remoteWorkspaceName: remoteWorkspace.name,
        authKind: syncAuthKindFromDiscovery(remoteState.authDiscovery),
        authToken: remoteState.authToken,
        refreshToken: remoteState.refreshToken || null,
        supabasePublishableKey: remoteState.provider === "uniseq" ? SUPABASE_PUBLISHABLE_KEY : null,
      });
      console.info("[uniseq-debug] handleConfigureSync configured", status);
      setSyncStatus(status);
      closeModal();
      const summary = await handleSyncNow();
      console.info("[uniseq-debug] handleConfigureSync sync summary", summary);
    } catch (error) {
      console.error("[uniseq-debug] handleConfigureSync failed", error);
      setActionError(normalizeError(error));
    } finally {
      console.info("[uniseq-debug] handleConfigureSync done");
      setBusyAction("");
    }
  }

  async function handleSyncNow() {
    if (manualSyncRunningRef.current) return null;
    manualSyncRunningRef.current = true;
    console.info("[uniseq-debug] handleSyncNow start");
    setForegroundSync("manual");
    workspaceSyncProgress.set({
      operation: "sync",
      phase: "listing",
      current: 0,
      total: 0,
      path: null,
      detail: "Preparing workspace sync",
    });
    setActionError(null);
    setStartupSyncError(null);
    try {
      setSyncStatus((current) => current ? { ...current, kind: "syncing" } : current);
      const summary = await invoke("sync_now");
      console.info("[uniseq-debug] handleSyncNow completed invoke", summary);
      setSyncStatus(summary.status);
      if (summary.conflicts?.length > 0) {
        openSyncConflictsModal();
      } else if (summary.deferred) {
        showNotice("Some files are still being edited or changed during sync. They will be checked again.", "sync_deferred");
      }
      return summary;
    } catch (error) {
      console.error("[uniseq-debug] handleSyncNow failed", error);
      setStartupSyncError(formatError(normalizeError(error)));
      await loadSyncStatus().catch(() => { });
      return null;
    } finally {
      console.info("[uniseq-debug] handleSyncNow cleanup");
      workspaceSyncProgress.set(null);
      manualSyncRunningRef.current = false;
      setForegroundSync((current) => (current === "manual" ? null : current));
    }
  }

  async function setWorkspaceSyncEnabled(enabled) {
    setBusyAction("sync-toggle");
    setActionError(null);
    try {
      const status = await invoke("set_workspace_sync_enabled", { enabled });
      setSyncStatus(status);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function loadSyncConflictDetail(path) {
    setBusyAction("sync-conflict");
    setActionError(null);
    try {
      const detail = await invoke("sync_conflict_detail", { path });
      setSyncConflictDetail(detail);
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function resolveSyncConflict(path, resolution, expected = syncConflictDetail?.expected) {
    setBusyAction("resolve-sync");
    setActionError(null);
    try {
      const summary = await invoke("resolve_sync_conflict", { path, resolution, expected });
      setSyncStatus(summary.status);
      setSyncConflictDetail(null);
      if (path.startsWith("uniseq/ai/")) {
        const id = path.match(/^uniseq\/ai\/sessions\/([^/]+)\.json$/)?.[1];
        if (id && resolution !== "use_local") {
          markSyncedChat(id);
          void refreshAiChatSessions();
        }
        return;
      }
      if (resolution === "use_remote") {
        await loadWorkspaceLists().catch(() => { });
        if (loadedPageId) {
          await loadPageContent(loadedPageId).catch(() => { });
          await loadPageLinkedRefs(loadedPageId).catch(() => { });
        }
      }
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function resolveAllSyncConflicts(resolution) {
    const conflicts = syncStatus?.conflicts ?? [];
    for (const conflict of conflicts) {
      // Stop if the user closed the modal or if a later conflict fails.
      // eslint-disable-next-line no-await-in-loop
      await resolveSyncConflict(conflict.path, resolution, conflict);
    }
    await loadSyncStatus().catch(() => { });
  }

  async function handleUniseqAuth(loadWorkspaces = true) {
    const { loginEmail: email, loginPassword: password, loginMode } = remoteState;
    if (!email.trim() || !password.trim()) return;
    setBusyAction("uniseq-login");
    setActionError(null);
    try {
      const data = await callSupabaseAuth(email.trim(), password, loginMode === "signup");
      if (loginMode === "signup" && !data.access_token) {
        setActionError({ code: "signup_confirm", message: "Check your email to confirm your account, then sign in." });
        return;
      }
      const userId = data.user?.id;
      const accessToken = data.access_token;
      if (!userId || !accessToken) {
        throw new Error("Authentication failed.");
      }
      const syncRootUrl = `${UNISEQ_SYNC_ROOT_PREFIX}/${userId}`;
      const discovery = await invoke("discover_sync_service", {
        provider: "uniseq",
        syncRootUrl,
      }).catch(() => ({ version: 1, auth: { type: "bearer" } }));
      let workspaces = [];
      if (loadWorkspaces) {
        try {
          const ws = await invoke("list_remote_workspaces", {
            provider: "uniseq",
            syncRootUrl,
            authToken: accessToken,
          });
          workspaces = Array.isArray(ws) ? ws : [];
        } catch (_) { /* no workspaces yet */ }
      }
      setRemoteState((current) => ({
        ...current,
        loggedInEmail: data.user.email ?? email.trim(),
        uniseqAccount: userId,
        authToken: accessToken,
        refreshToken: data.refresh_token ?? "",
        authDiscovery: discovery,
        authLoadedRootUrl: syncRootUrl,
        workspaces,
        selectedWorkspaceId: retainRemoteWorkspaceSelection(workspaces, current.selectedWorkspaceId),
        newWorkspaceName: "",
        loadedRootUrl: syncRootUrl,
      }));
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  function handleUniseqSignOut() {
    setRemoteState((current) => clearRemoteLoginState(current));
  }

  async function handleDeleteRemoteAccount() {
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    if (remoteState.provider !== "uniseq" || !remoteState.loggedInEmail || !syncRootUrl) {
      return;
    }
    if (!window.confirm(`Delete account "${remoteState.loggedInEmail}"? This permanently deletes everything from the cloud in this account, including all remote workspaces and files. Your local workspace stays on this device and will become unsynced.`)) {
      return;
    }
    setBusyAction("delete-remote-account");
    setActionError(null);
    try {
      await invoke("delete_remote_account", {
        provider: "uniseq",
        syncRootUrl,
        authToken: remoteState.authToken,
      });
      setRemoteState((current) => clearRemoteLoginState(current));
      setModal(null);
      setNotice({ kind: "success", message: "Account deleted. Cloud data was removed; local workspace remains and is now unsynced." });
      if (workspace?.root_path) {
        await loadSyncStatus().catch(() => { });
      } else {
        setSyncStatus(null);
      }
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  function handleSelectRemoteOpenTab(nextTab) {
    setRemoteOpenStep("remote");
    setRemoteLocalState(INITIAL_REMOTE_LOCAL_STATE);
    setRemoteOpenTab(nextTab);
    if (nextTab === "uniseq" || nextTab === "custom") {
      setRemoteState((current) => (
        current.provider === nextTab
          ? current
          : { ...current, ...remoteProviderStatePatch(nextTab) }
      ));
    }
  }

  function renderRemoteSetupFields(mode = "open", { showProviderTabs = true } = {}) {
    const syncRootUrl = syncRootFromRemoteState(remoteState);
    const isSyncSetup = mode === "sync-setup";
    const syncSetupWorkspaceName = isSyncSetup ? workspaceNameFromRootPath(workspace?.root_path) : "";
    const workspacesLoaded = remoteState.loadedRootUrl === syncRootUrl && syncRootUrl;
    const authDiscoveryLoaded = remoteState.authLoadedRootUrl === syncRootUrl && syncRootUrl;
    const bearerRequired = authDiscoveryLoaded && syncRequiresBearer(remoteState);
    const authInstructions = remoteState.authDiscovery?.auth?.instructions;
    const isUniseqLoggedIn = remoteState.provider === "uniseq" && !!remoteState.loggedInEmail;
    return (
      <>
        {showProviderTabs ? (
          <div className="remote-provider-toggle" role="tablist">
            <button
              className={remoteState.provider === "uniseq" ? "onboard-tab onboard-tab--active" : "onboard-tab"}
              type="button"
              onClick={() => setRemoteState((current) => ({ ...current, ...remoteProviderStatePatch("uniseq") }))}
            >
              Uniseq Sync
            </button>
            <button
              className={remoteState.provider === "custom" ? "onboard-tab onboard-tab--active" : "onboard-tab"}
              type="button"
              onClick={() => setRemoteState((current) => ({ ...current, ...remoteProviderStatePatch("custom") }))}
            >
              Custom URL
            </button>
          </div>
        ) : null}
        {remoteState.provider === "uniseq" ? (
          isUniseqLoggedIn ? (
            <div className="remote-auth-panel">
              <div className="remote-auth-status">
                <span>Signed in as <strong>{remoteState.loggedInEmail}</strong></span>
                <button type="button" className="secondary-button" onClick={handleUniseqSignOut}>
                  Sign out
                </button>
              </div>
            </div>
          ) : (
            <div className="remote-auth-panel">
              <div className="feature-note feature-note--compact">
                <div className="feature-note-title">
                  <span className="feature-badge feature-badge--soft">Beta</span>
                  <span>Early access based on Supabase free tier.</span>
                </div>
              </div>
              <div className="remote-provider-toggle" role="tablist">
                <button
                  className={remoteState.loginMode === "login" ? "onboard-tab onboard-tab--active" : "onboard-tab"}
                  type="button"
                  onClick={() => setRemoteState((c) => ({ ...c, loginMode: "login" }))}
                >
                  Sign in
                </button>
                <button
                  className={remoteState.loginMode === "signup" ? "onboard-tab onboard-tab--active" : "onboard-tab"}
                  type="button"
                  onClick={() => setRemoteState((c) => ({ ...c, loginMode: "signup" }))}
                >
                  Sign up
                </button>
              </div>
              <div className="field">
                <span>Email</span>
                <input
                  type="email"
                  value={remoteState.loginEmail}
                  placeholder="you@example.com"
                  autoComplete="username"
                  onChange={(e) => setRemoteState((c) => ({ ...c, loginEmail: e.target.value }))}
                  onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); void handleUniseqAuth(); } }}
                />
              </div>
              <div className="field">
                <span>Password</span>
                <input
                  type="password"
                  value={remoteState.loginPassword}
                  placeholder="••••••••"
                  autoComplete={remoteState.loginMode === "signup" ? "new-password" : "current-password"}
                  onChange={(e) => setRemoteState((c) => ({ ...c, loginPassword: e.target.value }))}
                  onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); void handleUniseqAuth(); } }}
                />
              </div>
              <button
                className="secondary-button"
                type="button"
                disabled={!remoteState.loginEmail.trim() || !remoteState.loginPassword.trim() || busyAction === "uniseq-login"}
                onClick={() => void handleUniseqAuth()}
              >
                {busyAction === "uniseq-login"
                  ? "Please wait..."
                  : remoteState.loginMode === "signup"
                    ? "Sign up"
                    : "Sign in"}
              </button>
            </div>
          )
        ) : (
          <>
            <div className="field">
              <span>Sync root URL</span>
              <input
                type="url"
                value={remoteState.syncRootUrl}
                placeholder="https://selfhosted.example.com/johndoe"
                onChange={(event) => setRemoteState((current) => ({
                  ...current,
                  syncRootUrl: event.target.value,
                  workspaces: [],
                  selectedWorkspaceId: "",
                  loadedRootUrl: "",
                  authDiscovery: null,
                  authToken: "",
                  authLoadedRootUrl: "",
                }))}
              />
            </div>
            <button
              className="secondary-button"
              type="button"
              disabled={!syncRootUrl || busyAction === "list-remote-workspaces" || (bearerRequired && !remoteState.authToken.trim())}
              onClick={() => void loadRemoteWorkspaces()}
            >
              {busyAction === "list-remote-workspaces" ? "Loading..." : bearerRequired ? "Continue" : isSyncSetup ? "Check access" : "Load workspaces"}
            </button>
            {bearerRequired ? (
              <div className="remote-auth-panel">
                <div className="field">
                  <span>Access token</span>
                  <input
                    type="password"
                    value={remoteState.authToken}
                    placeholder="Bearer token"
                    onChange={(event) => setRemoteState((current) => ({
                      ...current,
                      authToken: event.target.value,
                      workspaces: [],
                      selectedWorkspaceId: "",
                      loadedRootUrl: "",
                    }))}
                  />
                </div>
                {remoteState.authDiscovery?.auth?.login_url ? (
                  <a href={remoteState.authDiscovery.auth.login_url} target="_blank" rel="noreferrer">
                    Open login
                  </a>
                ) : null}
                {authInstructions ? (
                  <p className="modal-hint">{authInstructions}</p>
                ) : null}
              </div>
            ) : null}
          </>
        )}
        {isSyncSetup ? (
          <p className="modal-hint">Select an existing remote workspace to reconnect, or choose Create new workspace.</p>
        ) : null}
        {workspacesLoaded ? (
          <div className="field">
            <span>Workspace</span>
            <ul className="workspace-picker">
              {remoteState.workspaces.map((ws) => (
                <li
                  key={ws.id}
                  className={`workspace-picker-item${remoteState.selectedWorkspaceId === ws.id ? " workspace-picker-item--selected" : ""}`}
                  onClick={() => handleSelectRemoteWorkspace(ws)}
                >
                  <span className="workspace-picker-label">
                    {ws.name || ws.id}
                    {remoteState.workspaces.some((other) => other.id !== ws.id && other.name === ws.name) ? (
                      <small> ({ws.id})</small>
                    ) : null}
                  </span>
                  <button
                    className="workspace-picker-delete"
                    type="button"
                    aria-label={`Delete remote workspace ${ws.name || ws.id}`}
                    title="Delete remote workspace"
                    disabled={busyAction === "delete-remote-workspace"}
                    onClick={(event) => {
                      event.preventDefault();
                      event.stopPropagation();
                      void handleDeleteRemoteWorkspace(ws);
                    }}
                  >
                    <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
                      <path d="M3.5 4.5h9" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
                      <path d="M6 4.5V3.4c0-.5.4-.9.9-.9h2.2c.5 0 .9.4.9.9v1.1" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
                      <path d="M5.1 6.2v5.4c0 .9.7 1.6 1.6 1.6h2.6c.9 0 1.6-.7 1.6-1.6V6.2" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
                      <path d="M7 7.2v4.1M9 7.2v4.1" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
                    </svg>
                  </button>
                </li>
              ))}
              <li
                className={`workspace-picker-item workspace-picker-item--new${remoteState.selectedWorkspaceId === "__new__" ? " workspace-picker-item--selected" : ""}`}
                onClick={() => setRemoteState((current) => ({
                  ...current,
                  selectedWorkspaceId: "__new__",
                  newWorkspaceName: isSyncSetup ? syncSetupWorkspaceName : current.newWorkspaceName,
                }))}
              >
                + Create new workspace
              </li>
              {remoteState.selectedWorkspaceId === "__new__" ? (
                <li className="workspace-picker-create-form">
                  <input
                    type="text"
                    value={remoteState.newWorkspaceName}
                    placeholder="Workspace name"
                    autoFocus
                    onClick={(event) => event.stopPropagation()}
                    onChange={(event) => setRemoteState((current) => ({
                      ...current,
                      newWorkspaceName: event.target.value,
                    }))}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        void handleCreateRemoteWorkspace();
                      } else if (event.key === "Escape") {
                        event.preventDefault();
                        setRemoteState((current) => ({
                          ...current,
                          selectedWorkspaceId: current.workspaces[0]?.id ?? "",
                          newWorkspaceName: "",
                        }));
                      }
                    }}
                  />
                  <div className="workspace-picker-create-actions">
                    <button
                      className="primary-button"
                      type="button"
                      onClick={() => void handleCreateRemoteWorkspace()}
                      disabled={!remoteState.newWorkspaceName.trim() || busyAction === "create-remote-workspace"}
                      aria-label="Create workspace"
                      title="Create workspace"
                    >
                      {busyAction === "create-remote-workspace" ? "..." : (
                        <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
                          <path d="M3.5 8.4 6.6 11.5 12.5 5.5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
                        </svg>
                      )}
                    </button>
                    <button
                      className="secondary-button"
                      type="button"
                      onClick={() => setRemoteState((current) => ({
                        ...current,
                        selectedWorkspaceId: current.workspaces[0]?.id ?? "",
                        newWorkspaceName: "",
                      }))}
                      aria-label="Cancel workspace creation"
                      title="Cancel workspace creation"
                    >
                      <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true">
                        <path d="M4.5 4.5 11.5 11.5M11.5 4.5 4.5 11.5" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                      </svg>
                    </button>
                  </div>
                </li>
              ) : null}
            </ul>
          </div>
        ) : null}
      </>
    );
  }

  function renderOpenRemoteForm() {
    const openingIcloud = remoteOpenTab === "icloud";
    return (
      <form className="create-form" onSubmit={openingIcloud ? handleOpenIcloudWorkspace : handleOpenRemoteWorkspace}>
        <div className="remote-provider-options" role="group" aria-label="Remote provider">
          {isIos ? (
            <button
              aria-pressed={remoteOpenTab === "icloud"}
              type="button"
              onClick={() => handleSelectRemoteOpenTab("icloud")}
            >
              iCloud
            </button>
          ) : null}
          <button
            aria-pressed={remoteOpenTab === "uniseq"}
            type="button"
            onClick={() => handleSelectRemoteOpenTab("uniseq")}
          >
            Uniseq Sync
          </button>
          <button
            aria-pressed={remoteOpenTab === "custom"}
            type="button"
            onClick={() => handleSelectRemoteOpenTab("custom")}
          >
            Custom URL
          </button>
        </div>
        {openingIcloud ? (
          <>
            <div className="field">
              <span>Workspace name</span>
              <input
                type="text"
                value={icloudFolderName}
                onChange={(event) => setIcloudFolderName(event.target.value)}
                placeholder="My Notes"
                autoFocus
              />
            </div>
            <button
              className="primary-button"
              type="submit"
              disabled={!icloudFolderName.trim() || busyAction === "open-icloud"}
            >
              {busyAction === "open-icloud" ? "Opening..." : "Open iCloud Workspace"}
            </button>
          </>
        ) : remoteOpenStep === "local-path" ? (
          <>
            <div className="field">
              <span>Local location</span>
              <div className="inline-field">
                <input
                  type="text"
                  value={remoteLocalState.parentPath}
                  readOnly
                  placeholder="Parent folder"
                  title={remoteLocalState.parentPath}
                />
                <button
                  className="primary-button"
                  type="button"
                  onClick={handleChooseRemoteLocalParent}
                  disabled={busyAction === "pick-remote-parent"}
                >
                  {busyAction === "pick-remote-parent" ? "Choosing..." : "Browse"}
                </button>
              </div>
            </div>
            <div className="field">
              <span>Local folder name</span>
              <input
                type="text"
                value={remoteLocalState.folderName}
                placeholder="My Notes"
                autoFocus
                onChange={(event) => setRemoteLocalState((current) => ({
                  ...current,
                  folderName: event.target.value,
                }))}
              />
            </div>
            <div className="remote-open-actions">
              <button
                className="secondary-button"
                type="button"
                onClick={() => setRemoteOpenStep("remote")}
              >
                Back
              </button>
              <button
                className="primary-button"
                type="submit"
                disabled={remoteLocalPathDisabled}
              >
                {busyAction === "open-remote" ? "Opening..." : "Open"}
              </button>
            </div>
          </>
        ) : (
          renderRemoteSetupFields("open", { showProviderTabs: false })
        )}
      </form>
    );
  }

  function renderSyncProgressOverlay() {
    if (busyAction !== "open-remote") return null;
    const progress = initialPullProgress;
    const total = Number(progress?.total ?? 0);
    const current = Math.min(Number(progress?.current ?? 0), total || Number(progress?.current ?? 0));
    const determinate = total > 0;
    const percent = determinate
      ? Math.max(current > 0 ? 4 : 0, Math.round((current / total) * 100))
      : null;

    return (
      <div className="progress-overlay" role="status" aria-live="polite" aria-busy="true">
        <div className="progress-card">
          <div className="progress-card-copy">
            <strong>Opening remote workspace</strong>
            <span>{progress?.detail ?? "Preparing remote workspace"}</span>
          </div>
          <div className={`progress-bar${determinate ? "" : " progress-bar--indeterminate"}`} aria-hidden="true">
            <div className="progress-bar-fill" style={determinate ? { width: `${percent}%` } : undefined} />
          </div>
          <div className="progress-meta">
            <span>{determinate ? `${current} / ${total}` : "Preparing..."}</span>
            {progress?.phase ? <span>{String(progress.phase).replaceAll("_", " ")}</span> : null}
          </div>
          {progress?.path ? (
            <div className="progress-path" title={progress.path}>
              {progress.path}
            </div>
          ) : null}
        </div>
      </div>
    );
  }

  async function renamePage(pageId, newTitle, onSuccess) {
    const trimmedTitle = newTitle.trim();
    if (!pageId || !trimmedTitle) return;
    if (trimmedTitle === pageLeafName(pageId)) {
      onSuccess?.();
      return;
    }

    setBusyAction("rename");
    setActionError(null);
    try {
      await invoke("rename_page", { pageId, newTitle: trimmedTitle });
      const newPageId = renamedPageIdForTitle(pageId, trimmedTitle);
      setPageOrderByParent((current) => remapPageOrderEntries(current, pageId, newPageId));
      transformSelectionHistory((entry) => remapPageSelectionEntry(entry, pageId, newPageId));
      setLoadedPageId((current) => remapSubtreePageId(current, pageId, newPageId));
      await loadWorkspaceLists();
      onSuccess?.(newPageId);
    } catch (error) {
      const normalized = normalizeError(error);
      if (normalized.code === "destination_page_exists") {
        const sourcePage = regularPages.find((page) => page.page_id === pageId);
        if (!sourcePage || sourcePage.child_page_count > 0) {
          setActionError(sourcePage?.child_page_count > 0 ? childPageMergeError() : normalized);
        } else {
          const targetPageId = renamedPageIdForTitle(pageId, trimmedTitle);
          const targetPage = regularPages.find((page) => page.page_id === targetPageId);
          setModal({
            type: "merge_page",
            sourcePageId: pageId,
            targetPageId,
            sourceTitle: pageLabel(sourcePage),
            targetTitle: pageLabel(targetPage ?? { page_id: targetPageId }),
          });
        }
      } else {
        setActionError(normalized);
      }
    } finally {
      setBusyAction("");
    }
  }

  async function handleConfirmRename(newTitle) {
    if (!modal?.pageId) return;
    await renamePage(modal.pageId, newTitle, () => closeModal());
  }

  async function handleConfirmRenameStream(newStreamName) {
    if (modal?.type !== "rename_stream" || !modal.streamName) return;
    const trimmedName = newStreamName.trim();
    if (!trimmedName || trimmedName === modal.streamName) {
      closeModal();
      return;
    }

    setBusyAction("rename_stream");
    setActionError(null);
    try {
      await invoke("rename_stream", {
        streamName: modal.streamName,
        newStreamName: trimmedName,
      });
      await handleReorderStreams(orderedStreamNames.map((name) => (
        name === modal.streamName ? trimmedName : name
      )));
      transformSelectionHistory((entry) => remapStreamSelectionEntry(entry, modal.streamName, trimmedName));
      await loadWorkspaceLists();
      closeModal();
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleEditorRenameSave() {
    if (!loadedPage) return;
    await renamePage(loadedPage.page_id, editorRenameValue, () => {
      const renamedPageId = renamedPageIdForTitle(loadedPage.page_id, editorRenameValue.trim());
      resetEditorRenameValue({
        ...loadedPage,
        page_id: renamedPageId,
        title: editorRenameValue.trim(),
      });
      editorTitleInputRef.current?.blur();
    });
  }

  async function handleConfirmMove(newParentPageId) {
    if (!modal?.pageId) return;
    setBusyAction("move");
    setActionError(null);
    try {
      await invoke("move_page", {
        pageId: modal.pageId,
        newParentPageId: newParentPageId || null,
      });
      const leafName = pageLeafName(modal.pageId);
      const newPageId = newParentPageId
        ? newParentPageId + "/" + leafName
        : "pages:" + leafName;
      setPageOrderByParent((current) => remapPageOrderEntries(current, modal.pageId, newPageId));
      transformSelectionHistory((entry) => remapPageSelectionEntry(entry, modal.pageId, newPageId));
      setLoadedPageId((current) => remapSubtreePageId(current, modal.pageId, newPageId));
      await loadWorkspaceLists();
      closeModal();
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleConfirmDelete() {
    if (!modal?.pageId) return;
    setBusyAction("delete");
    setActionError(null);
    try {
      await invoke("delete_page", { pageId: modal.pageId });
      applyDeletedPageIds([modal.pageId]);
      await loadWorkspaceLists();
      closeModal();
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleConfirmRemoveEmpty() {
    if (modal?.type !== "remove_empty") return;

    const emptyPages = Array.isArray(modal.pages) ? modal.pages : [];
    if (emptyPages.length === 0) {
      closeModal();
      return;
    }

    setBusyAction("remove-empty");
    setActionError(null);
    const removedPageIds = [];

    try {
      for (const page of emptyPages) {
        const streamName = readStreamName(page.location);
        if (streamName) {
          await invoke("delete_stream_page", {
            streamName,
            dateName: pageLeafName(page.page_id),
          });
        } else {
          await invoke("delete_page", { pageId: page.page_id });
        }
        removedPageIds.push(page.page_id);
      }

      applyDeletedPageIds(removedPageIds);
      await loadWorkspaceLists();
      closeModal();
      setNotice({
        id: Date.now(),
        code: "remove_empty",
        message: `Removed ${removedPageIds.length} empty ${removedPageIds.length === 1 ? "file" : "files"}.`,
      });
    } catch (error) {
      if (removedPageIds.length > 0) {
        const removedPageIdSet = new Set(removedPageIds);
        applyDeletedPageIds(removedPageIds);
        setModal((current) => current?.type === "remove_empty"
          ? {
            ...current,
            pages: (current.pages ?? []).filter((page) => !removedPageIdSet.has(page.page_id)),
          }
          : current);
        await loadWorkspaceLists().catch(() => { });
      }
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function handleConfirmMergePage() {
    if (modal?.type !== "merge_page") return;
    const { sourcePageId, targetPageId } = modal;
    const shouldActivateTarget = selectedPageId === sourcePageId || loadedPageId === sourcePageId;
    setBusyAction("merge");
    setActionError(null);
    try {
      await invoke("merge_page", { sourcePageId, targetPageId });
      setPageOrderByParent((current) => removePageOrderEntries(current, sourcePageId));
      transformSelectionHistory((entry) => (
        entry.kind === "page" && entry.pageId === sourcePageId
          ? { kind: "page", pageId: targetPageId }
          : entry
      ));
      if (loadedPageId === sourcePageId) {
        setLoadedPageId(targetPageId);
      }
      await loadWorkspaceLists();
      if (shouldActivateTarget) {
        await Promise.all([
          loadPageContent(targetPageId),
          loadPageLinkedRefs(targetPageId),
        ]);
      }
      closeModal();
    } catch (error) {
      setActionError(normalizeError(error));
    } finally {
      setBusyAction("");
    }
  }

  async function persistSiblingOrder(parentPageId, orderedChildPageIds) {
    const parentKey = parentOrderKey(parentPageId);
    setPageOrderByParent((current) => ({
      ...current,
      [parentKey]: orderedChildPageIds,
    }));
    await invoke("set_page_sibling_order", {
      parentPageId: parentPageId ?? null,
      orderedChildPageIds,
    });
  }

  function clearPendingDragState() {
    if (dragLongPressTimerRef.current) {
      clearTimeout(dragLongPressTimerRef.current);
      dragLongPressTimerRef.current = null;
    }
    if (dragHoverExpandTimerRef.current) {
      clearTimeout(dragHoverExpandTimerRef.current.timerId ?? dragHoverExpandTimerRef.current);
      dragHoverExpandTimerRef.current = null;
    }
  }

  function computeDragHover(clientX, clientY, sourcePageId) {
    const row = document.elementFromPoint(clientX, clientY)?.closest?.("[data-page-row='true']");
    if (!row) {
      return null;
    }

    const targetPageId = row.getAttribute("data-page-id");
    const targetPage = regularPagesById.get(targetPageId);
    if (!targetPage || targetPageId === sourcePageId || isPageInSubtree(targetPageId, sourcePageId)) {
      return null;
    }

    const rect = row.getBoundingClientRect();
    const upperBound = rect.top + rect.height * 0.28;
    const lowerBound = rect.bottom - rect.height * 0.28;
    const mode = clientY <= upperBound ? "before" : clientY >= lowerBound ? "after" : "child";
    const parentPageId =
      mode === "child" ? targetPage.page_id : targetPage.parent_page_id ?? null;

    return {
      mode,
      pageId: targetPage.page_id,
      parentPageId,
    };
  }

  async function performTreeDrop(currentDragState) {
    const hover = currentDragState?.hover;
    const sourcePageId = currentDragState?.sourcePageId;
    if (!hover || !sourcePageId) {
      return;
    }

    const sourcePage = regularPagesById.get(sourcePageId);
    if (!sourcePage) {
      return;
    }

    const oldParentPageId = sourcePage.parent_page_id ?? null;
    const leafName = pageLeafName(sourcePageId);
    const newParentPageId = hover.parentPageId ?? null;
    const newPageId = newParentPageId ? `${newParentPageId}/${leafName}` : `pages:${leafName}`;
    const nextOrderParentId = hover.mode === "child" ? hover.pageId : newParentPageId;
    const targetParentPageId = hover.mode === "child" ? hover.pageId : hover.parentPageId ?? null;
    const currentSiblingOrder = orderChildPageIdsForParent(regularPages, targetParentPageId, pageOrderByParent);

    let nextSiblingOrder;
    if (hover.mode === "child") {
      nextSiblingOrder = [...currentSiblingOrder.filter((pageId) => pageId !== sourcePageId), newPageId];
    } else {
      nextSiblingOrder = insertPageIdRelative(
        currentSiblingOrder.map((pageId) => (pageId === sourcePageId ? newPageId : pageId)),
        newPageId,
        hover.pageId,
        hover.mode,
      );
    }

    const oldParentNextOrder = orderChildPageIdsForParent(regularPages, oldParentPageId, pageOrderByParent)
      .filter((pageId) => pageId !== sourcePageId);

    const isSameParent = oldParentPageId === newParentPageId;
    const isStructuralMove = sourcePageId !== newPageId;
    const isOrderChanged = !areArraysEqual(currentSiblingOrder, nextSiblingOrder);

    if (!isStructuralMove && !isOrderChanged) {
      return;
    }

    setBusyAction("drag-move");
    setActionError(null);

    try {
      if (isStructuralMove) {
        await invoke("move_page", {
          pageId: sourcePageId,
          newParentPageId: newParentPageId ?? null,
        });
        setPageOrderByParent((current) => remapPageOrderEntries(current, sourcePageId, newPageId));
        transformSelectionHistory((entry) => remapPageSelectionEntry(entry, sourcePageId, newPageId));
        setLoadedPageId((current) => remapSubtreePageId(current, sourcePageId, newPageId));
      }

      if (!isSameParent) {
        await persistSiblingOrder(oldParentPageId, oldParentNextOrder);
      }
      await persistSiblingOrder(nextOrderParentId, nextSiblingOrder);
      if (isStructuralMove) {
        await loadWorkspaceLists();
      }
    } catch (error) {
      setActionError(normalizeError(error));
      await loadWorkspaceLists().catch(() => { });
    } finally {
      setBusyAction("");
    }
  }

  function handleDragItemPointerDown(event, sourcePageId, sourceLabel) {
    if (busyAction || modal) {
      return;
    }

    if (event.pointerType !== "mouse") {
      return;
    }

    clearPendingDragState();

    const nextDragState = {
      sourcePageId,
      sourceLabel,
      pointerId: event.pointerId,
      pointerType: "mouse",
      startX: event.clientX,
      startY: event.clientY,
      clientX: event.clientX,
      clientY: event.clientY,
      hover: null,
      active: false,
    };

    setDragState(nextDragState);
  }

  function handleDragItemTouchStart(event, sourcePageId, sourceLabel) {
    if (busyAction || modal || event.touches.length !== 1) {
      return;
    }

    clearPendingDragState();
    // Touch stays on its native scroll path until long-press promotion flips it
    // into an active drag; pointer capture was the wrong primitive for this case.
    dragLongPressTimerRef.current = startLongPressTouchDrag({
      event,
      longPressMs: DRAG_LONG_PRESS_MS,
      setDragState,
      buildDragState: (touch) => ({
        sourcePageId,
        sourceLabel,
        pointerId: touch.identifier,
        pointerType: "touch",
        startX: touch.clientX,
        startY: touch.clientY,
        clientX: touch.clientX,
        clientY: touch.clientY,
        hover: null,
        active: false,
      }),
      matchesDragState: (current, nextDragState) => (
        current
        && current.pointerId === nextDragState.pointerId
        && current.sourcePageId === nextDragState.sourcePageId
      ),
    });
  }

  async function handleMinimizeWindow() {
    await appWindow.minimize();
  }

  async function handleToggleMaximizeWindow() {
    await appWindow.toggleMaximize();
    setWindowIsMaximized(await appWindow.isMaximized());
  }

  async function handleCloseWindow() {
    await appWindow.close();
  }


  useEffect(() => {
    const unlistenPromise = listen("deep-link-url", async (event) => {
      let fragment;
      try {
        fragment = new URL(event.payload).hash.slice(1);
      } catch {
        return;
      }
      const params = new URLSearchParams(fragment);
      const accessToken = params.get("access_token");
      const refreshToken = params.get("refresh_token") ?? "";
      if (!accessToken) return;
      try {
        const res = await fetch(`${SUPABASE_URL}/auth/v1/user`, {
          headers: { Authorization: `Bearer ${accessToken}`, apikey: SUPABASE_PUBLISHABLE_KEY },
        });
        if (!res.ok) return;
        const user = await res.json();
        if (!user.id) return;
        const syncRootUrl = `${UNISEQ_SYNC_ROOT_PREFIX}/${user.id}`;
        const discovery = await invoke("discover_sync_service", { provider: "uniseq", syncRootUrl })
          .catch(() => ({ version: 1, auth: { type: "bearer" } }));
        let workspaces = [];
        try {
          const ws = await invoke("list_remote_workspaces", { provider: "uniseq", syncRootUrl, authToken: accessToken });
          workspaces = Array.isArray(ws) ? ws : [];
        } catch (_) { /* no workspaces yet */ }
        setRemoteState((current) => ({
          ...current,
          loggedInEmail: user.email ?? "",
          uniseqAccount: user.id,
          authToken: accessToken,
          refreshToken,
          authDiscovery: discovery,
          authLoadedRootUrl: syncRootUrl,
          workspaces,
          selectedWorkspaceId: retainRemoteWorkspaceSelection(workspaces, current.selectedWorkspaceId),
          newWorkspaceName: "",
          loadedRootUrl: syncRootUrl,
          loginMode: "login",
        }));
        setActionError(null);
      } catch (_) { /* ignore */ }
    });
    return () => { void unlistenPromise.then((unlisten) => unlisten()); };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!showDesktopWindowControls) return;

    let cancelled = false;

    async function syncWindowMaximizedState() {
      const maximized = await appWindow.isMaximized();
      if (!cancelled) {
        setWindowIsMaximized(maximized);
      }
    }

    void syncWindowMaximizedState();
    const unlistenPromise = appWindow.onResized(() => {
      void syncWindowMaximizedState();
    });

    return () => {
      cancelled = true;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [showDesktopWindowControls]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!dragState) {
      clearPendingDragState();
      return undefined;
    }

    const updateDragHover = (clientX, clientY) => {
      const hover = computeDragHover(clientX, clientY, dragState.sourcePageId);
      setDragState((current) => (current ? {
        ...current,
        hover,
        clientX,
        clientY,
      } : current));

      if (
        hover?.mode === "child" &&
        regularPagesById.get(hover.pageId)?.child_page_count > 0 &&
        !expandedPageIds[hover.pageId]
      ) {
        if (dragHoverExpandTimerRef.current?.pageId !== hover.pageId) {
          clearTimeout(dragHoverExpandTimerRef.current?.timerId);
          dragHoverExpandTimerRef.current = {
            pageId: hover.pageId,
            timerId: window.setTimeout(() => {
              setExpandedPageIds((current) => ({ ...current, [hover.pageId]: true }));
              dragHoverExpandTimerRef.current = null;
            }, AUTO_EXPAND_ON_HOVER_MS),
          };
        }
      } else if (dragHoverExpandTimerRef.current) {
        clearTimeout(dragHoverExpandTimerRef.current.timerId);
        dragHoverExpandTimerRef.current = null;
      }
    };

    if (dragState.pointerType === "touch") {
      return attachTouchDragListeners({
        dragState,
        setDragState,
        clearPendingDragState,
        moveSlopPx: DRAG_MOVE_SLOP_PX,
        updateHover: updateDragHover,
        onDrop: async (currentDragState) => {
          suppressPageClickRef.current = true;
          await performTreeDrop(currentDragState);
        },
      });
    }

    const handlePointerMove = (event) => {
      if (event.pointerId !== dragState.pointerId) {
        return;
      }

      if (!dragState.active) {
        const distance = Math.hypot(event.clientX - dragState.startX, event.clientY - dragState.startY);
        if (distance > DRAG_MOVE_SLOP_PX) {
          suppressPageClickRef.current = true;
          setDragState((current) => current ? {
            ...current,
            active: true,
            clientX: event.clientX,
            clientY: event.clientY,
          } : current);
        }
        return;
      }

      if (event.cancelable) {
        event.preventDefault();
      }

      updateDragHover(event.clientX, event.clientY);
    };

    const finishDrag = async (event) => {
      if (event.pointerId !== dragState.pointerId) {
        return;
      }
      clearPendingDragState();
      const currentDragState = dragState;
      setDragState(null);
      if (currentDragState.active) {
        suppressPageClickRef.current = true;
        await performTreeDrop(currentDragState);
      }
    };

    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", finishDrag);
    window.addEventListener("pointercancel", finishDrag);

    return () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", finishDrag);
      window.removeEventListener("pointercancel", finishDrag);
    };
  }, [dragState, expandedPageIds, pageOrderByParent, regularPages]);

  function handleWindowDragMouseDown(event) {
    if (!showDesktopWindowControls) {
      return;
    }

    if (event.button !== 0) {
      return;
    }

    const target = event.target;
    if (!(target instanceof Element)) {
      return;
    }

    if (
      target.closest(
        'button, input, textarea, select, option, a, summary, [role="button"], [data-no-window-drag="true"]',
      )
    ) {
      return;
    }

    void appWindow.startDragging();
  }

  function handlePageEditorWrapperPointerDown(event) {
    if (event.target.closest?.(".cm-content")) {
      return;
    }
    if (event.button !== undefined && event.button !== 0) {
      return;
    }

    const didFocus = pageEditorFocusRef.current?.({ atEnd: true });
    if (!didFocus) {
      event.currentTarget.querySelector(".cm-content")?.focus();
    }
    if (event.pointerType === "mouse") {
      event.preventDefault();
    }
  }

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", darkMode ? "dark" : "light");
    localStorage.setItem("theme", darkMode ? "dark" : "light");
  }, [darkMode]);

  useEffect(() => {
    setRemoteOpenStep("remote");
    setRemoteLocalState(INITIAL_REMOTE_LOCAL_STATE);
  }, [onboardingTab]);

  useEffect(() => {
    if (mode !== "workspace" || !workspaceRoot) return;
    let active = true;
    const subscription = listen("workspace-order-changed", ({ payload }) => {
      if (active && payload === workspaceRoot.replaceAll("\\", "/")) {
        void loadWorkspaceLists().catch((error) => setActionError(normalizeError(error)));
      }
    });
    return () => {
      active = false;
      void subscription.then((stop) => stop(), () => {});
    };
  }, [mode, workspaceRoot]);

  useEffect(() => {
    if (!Number.isFinite(sidebarWidth)) {
      localStorage.removeItem(SIDEBAR_WIDTH_STORAGE_KEY);
      return;
    }
    localStorage.setItem(SIDEBAR_WIDTH_STORAGE_KEY, String(sidebarWidth));
  }, [sidebarWidth]);

  useEffect(() => {
    localStorage.setItem(SIDEBAR_COLLAPSED_STORAGE_KEY, sidebarCollapsed ? "true" : "false");
  }, [sidebarCollapsed]);

  useEffect(() => {
    localStorage.setItem(HIDE_EMPTY_STREAM_DATES_STORAGE_KEY, String(hideEmptyStreamDates));
  }, [hideEmptyStreamDates]);

  useEffect(() => {
    if (!workspace?.root_path) return;

    const expandedIds = Object.keys(expandedPageIds).filter((pageId) => expandedPageIds[pageId]);
    try {
      localStorage.setItem(
        `${EXPANDED_PAGE_IDS_STORAGE_KEY_PREFIX}${workspace.root_path}`,
        JSON.stringify(expandedIds),
      );
    } catch {
      // Keep the tree interactive when local storage is unavailable.
    }
  }, [expandedPageIds, workspace?.root_path]);

  useEffect(() => {
    function handleClickOutside(event) {
      if (menuRef.current && !menuRef.current.contains(event.target)) {
        setMenuOpen(false);
      }
    }
    if (menuOpen) {
      document.addEventListener("mousedown", handleClickOutside);
      return () => document.removeEventListener("mousedown", handleClickOutside);
    }
  }, [menuOpen]);

  useEffect(() => {
    function handleClickOutside(event) {
      if (
        !event.target.closest(".page-tree-menu-wrap")
        && !event.target.closest(".page-tree-dropdown")
      ) {
        setPageMenuOpenId(null);
      }
    }

    function handleScroll(event) {
      if (event.target.closest?.(".page-tree-dropdown")) {
        return;
      }
      setPageMenuOpenId(null);
    }

    if (pageMenuOpenId !== null) {
      document.addEventListener("mousedown", handleClickOutside);
      document.addEventListener("scroll", handleScroll, true);
      return () => {
        document.removeEventListener("mousedown", handleClickOutside);
        document.removeEventListener("scroll", handleScroll, true);
      };
    }
  }, [pageMenuOpenId]);


  useEffect(() => {
    const subscriptions = [
      listen("sync-background-finished", ({ payload }) => {
        workspaceSyncProgress.set(null);
        startTransition(() => {
          if (payload.full && startupSyncRootRef.current === payload.root) {
            startupSyncRootRef.current = null;
            setForegroundSync((current) => (current === "startup" ? null : current));
            setStartupSyncError(payload.error);
          } else if (payload.full && !payload.error) {
            setStartupSyncError(null);
          }
        });
      }),
    ];
    backgroundSyncListenerReadyRef.current = Promise.all(subscriptions);
    void backgroundSyncListenerReadyRef.current.catch(console.error);
    return () => {
      for (const subscription of subscriptions) void subscription.then((unlisten) => unlisten(), () => {});
    };
  }, [workspaceSyncProgress]);

  useEffect(() => {
    isBootEffectMountedRef.current = true;

    async function boot() {
      if (didAttemptBootRef.current) {
        return;
      }
      didAttemptBootRef.current = true;

      setMode("booting");
      setStartupError(null);

        try {
          await backgroundSyncListenerReadyRef.current;
          if (await invoke("has_pending_remote_workspace").catch(() => false)) {
            const resumed = await openRemoteWorkspace(null, { resume: true });
            if (resumed) return;
          }
          const lastWorkspacePath = await invoke("get_last_workspace_path");
          if (!lastWorkspacePath) {
            if (isBootEffectMountedRef.current) {
              setMode("onboarding");
            }
            return;
          }

          await backgroundSyncListenerReadyRef.current;
          startupSyncRootRef.current = lastWorkspacePath.replaceAll("\\", "/");
          await openWorkspaceRoot(lastWorkspacePath, { showStartupSyncStatus: true });
        } catch (error) {
          startupSyncRootRef.current = null;
          await invoke("clear_last_workspace_path").catch(() => undefined);

          if (isBootEffectMountedRef.current) {
            setStartupError({
              code: "workspace_reopen_failed",
              message:
                "The last workspace could not be reopened. Choose a workspace folder or create a new one.",
              path: null,
              cause: normalizeError(error),
            });
            setMode("onboarding");
          }
        }
      }

    void boot();

    return () => {
      isBootEffectMountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    async function resumeOnReturn() {
      if (document.hidden) return;
      if (remoteOpenRunningRef.current) {
        retryRemoteOnReturnRef.current = true;
        return;
      }
      if (mode !== "onboarding" || busyAction) return;
      const pending = await invoke("has_pending_remote_workspace").catch(() => false);
      if (pending && active && !document.hidden) {
        await openRemoteWorkspace(null, { resume: true });
      }
    }

    document.addEventListener("visibilitychange", resumeOnReturn);
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", resumeOnReturn);
    };
  }, [mode, busyAction]); // eslint-disable-line react-hooks/exhaustive-deps

  useLayoutEffect(() => {
    if (mode !== "workspace" || !workspaceRoot || selectionHistoryState.rootPath !== workspaceRoot) return;
    writeWorkspaceNavigation(localStorage, workspaceRoot, selection, lastStreamDate);
  }, [mode, workspaceRoot, selectionHistoryState.rootPath, selection, lastStreamDate]);

  // Auto-select the first page when the page list changes.
  // Depends on `pages` (state, stable reference), not `regularPages` (computed, new ref every render).
  useEffect(() => {
    if (mode !== "workspace") {
      return;
    }

    if (streamSelection !== null) {
      return;
    }

    if (regularPages.length === 0) {
      replaceSelection({ kind: "page", pageId: "" });
      setSelectedPageText("");
      return;
    }

    if (!regularPages.some((page) => page.page_id === selectedPageId)) {
      replaceSelection({ kind: "page", pageId: regularPages[0].page_id });
    }
  }, [mode, pages, streamSelection]); // eslint-disable-line react-hooks/exhaustive-deps

  // Chat transcripts belong to the open workspace. Load them at startup and clear any
  // transcript state retained from the previously open workspace.
  useEffect(() => {
    if (mode !== "workspace" || !workspace) {
      return;
    }

    if (aiChatRequestRef.current) void invoke("stop_ai_chat", { requestId: aiChatRequestRef.current });
    aiChatOpenSeqRef.current += 1;
    setAiChat((current) => createClosedAiChatState(current.apiKey, current.model));
    void refreshAiChatSessions();
  }, [mode, workspace?.root_path]); // eslint-disable-line react-hooks/exhaustive-deps

  // Load the selected page and keep its result scoped to the current navigation.
  useEffect(() => {
    if (mode !== "workspace" || !selectedPageId) {
      return;
    }

    const workspaceSession = workspaceSessionRef.current;
    let active = true;
    const commit = (update) => {
      if (active && workspaceSession === workspaceSessionRef.current && selectedPageIdRef.current === selectedPageId) update();
    };

    Promise.all([
      loadPageContent(selectedPageId, commit),
      loadPageLinkedRefs(selectedPageId, commit),
    ]).catch((error) => commit(() => setActionError(normalizeError(error))));

    return () => {
      active = false;
    };
  }, [mode, workspaceRoot, selectedPageId]);

  const refreshWorkspaceEventsRef = useRef(null);
  refreshWorkspaceEventsRef.current = async (events, isActive) => {
    const reloaded = events.some((event) => event.type === "workspace_reloaded");
    const changedPageIds = new Set(events
      .filter((event) => event.type === "pages_changed")
      .flatMap((event) => event.page_ids));
    const removedPageIds = new Set(events
      .filter((event) => event.type === "page_removed")
      .map((event) => event.page_id));
    if (!reloaded && !changedPageIds.size && !removedPageIds.size) return;

    const changes = { reloaded, changedPageIds, removedPageIds };
    const commit = (update) => {
      if (isActive()) startTransition(update);
    };
    const applyLists = (update) => commit(() => {
      update?.();
      setStreamReloads((current) => updateStreamReloads(current, changes));
      if (!removedPageIds.size) return;

      transformSelectionHistory((entry, index, currentIndex) => {
        if (entry.kind !== "page") return entry;
        for (const pageId of removedPageIds) {
          if (!removePageSelectionEntry(entry, pageId)) {
            return index === currentIndex ? defaultStreamSelection() : null;
          }
        }
        return entry;
      });
      if (removedPageIds.has(loadedPageIdRef.current)) {
        setSelectedPageText("");
        setSelectedPageRevision(null);
        setReferenceResult(null);
        setLoadedPageId(null);
      }
    });
    await loadWorkspaceLists(applyLists).catch(() => applyLists());
    if (!isActive()) return;

    const pageId = loadedPageIdRef.current;
    if (!pageId || removedPageIds.has(pageId) || selectedPageIdRef.current !== pageId) return;
    const commitPage = (update) => {
      if (selectedPageIdRef.current === pageId) commit(update);
    };
    const refreshContent = changedPageIds.has(pageId);
    const refreshRefs = reloaded || refreshContent || linkedRefs.some(({ source_page_id }) =>
      changedPageIds.has(source_page_id) || removedPageIds.has(source_page_id));
    await Promise.allSettled([
      refreshContent && loadPageContent(pageId, commitPage),
      refreshRefs && loadPageLinkedRefs(pageId, commitPage),
    ]);
  };

  // Apply each batch before draining again so a large pull cannot queue overlapping refreshes.
  useEffect(() => {
    if (mode !== "workspace" || !workspaceRoot) return;
    const root = workspaceRoot.replaceAll("\\", "/");
    let active = true;
    let timer = setTimeout(poll, 250);
    async function poll() {
      try {
        const events = await invoke("drain_workspace_events", { root });
        if (active && events.length) await refreshWorkspaceEventsRef.current(events, () => active);
      } catch {
        // The workspace can close between polls.
      } finally {
        if (active) timer = setTimeout(poll, 250);
      }
    }
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [mode, workspaceRoot]);

  // Listen for sync-status events emitted by the Rust background sync loop.
  useEffect(() => {
    let unlisten;
    listen("sync-status", (event) => {
      startTransition(() => setSyncStatus(event.payload));
    }).then((fn) => { unlisten = fn; });
    return () => { unlisten?.(); };
  }, []);

  useEffect(() => {
    const subscription = listen("sync-progress", (event) => {
      const progress = coerceSyncProgress(event.payload);
      if (progress?.operation === "initial_pull" && remoteOpenRunningRef.current) {
        setInitialPullProgress(progress);
      } else if (progress?.operation === "sync" && !remoteOpenRunningRef.current) {
        workspaceSyncProgress.set({ ...progress, showCount: event.payload.show_count === true });
      }
    });
    syncProgressListenerReadyRef.current = subscription;
    void subscription.catch(console.error);
    return () => { void subscription.then((unlisten) => unlisten(), () => {}); };
  }, [workspaceSyncProgress]);

  useEffect(() => {
    if (mode !== "workspace") {
      workspaceSyncProgress.set(null);
    }
  }, [mode, workspaceSyncProgress]);

  useEffect(() => {
    if (!selectedPageId) {
      return;
    }

    const pagesById = new Map(regularPages.map((page) => [page.page_id, page]));
    const ancestorPageIds = collectAncestorPageIds(selectedPageId, pagesById);
    if (ancestorPageIds.length === 0) {
      return;
    }

    setExpandedPageIds((current) => {
      let changed = false;
      const next = { ...current };

      for (const ancestorPageId of ancestorPageIds) {
        if (!next[ancestorPageId]) {
          next[ancestorPageId] = true;
          changed = true;
        }
      }

      return changed ? next : current;
    });
  }, [selectedPageId, pages]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    resetEditorRenameValue(loadedPage);
  }, [loadedPageId, loadedPage?.title]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (mode !== "workspace" || !workspace || (modal && modal.type !== "search")) return;

    function handleSearchShortcut(event) {
      if (
        !(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey
        || event.isComposing || event.key.toLowerCase() !== "k"
      ) return;
      event.preventDefault();
      if (!modal && !event.repeat) {
        setMenuOpen(false);
        setModal({ type: "search" });
      }
    }

    window.addEventListener("keydown", handleSearchShortcut, true);
    return () => window.removeEventListener("keydown", handleSearchShortcut, true);
  }, [mode, workspace, modal]);

  const visibleError =
    startupError?.cause ?? actionError ?? (startupError ? normalizeError(startupError) : null);
  const remoteSyncRootUrl = syncRootFromRemoteState(remoteState);
  const currentWorkspaceName = workspaceNameFromRootPath(workspace?.root_path);
  const remoteWorkspace = selectedRemoteWorkspace(remoteState);
  const remoteWorkspaceName = remoteWorkspace?.name ?? remoteState.newWorkspaceName.trim();
  const remoteWorkspaceId = remoteWorkspace?.id ?? "";
  const canUseRemoteWorkspace = remoteState.selectedWorkspaceId === "__new__"
      ? Boolean(remoteState.newWorkspaceName.trim())
      : Boolean(remoteWorkspaceId);
  const remoteBearerRequired = syncRequiresBearer(remoteState);
  const remoteDisabled =
    busyAction === "open-remote" ||
    busyAction === "configure-sync" ||
    !remoteSyncRootUrl ||
    (remoteBearerRequired && !remoteState.authToken.trim()) ||
    !canUseRemoteWorkspace;
  const remoteLocalPathDisabled =
    busyAction === "open-remote" ||
    !remoteLocalState.parentPath ||
    !remoteLocalState.folderName.trim();
  const syncConflicts = syncStatus?.conflicts ?? [];
  const syncIndicator = workspace ? (
    <WorkspaceSyncIndicator store={workspaceSyncProgress} foregroundSync={foregroundSync} />
  ) : null;

  if (mode === "booting") {
    return (
      <main className="app-shell">
        <div className="onboard-topbar" onMouseDown={handleWindowDragMouseDown}>
          {renderWindowControls()}
        </div>
        <section className="workspace-splash">
          <div className="splash-signature">
            <img src="/uniseq.svg" alt="" width="44" height="44" />
            <h1>Uniseq</h1>
          </div>
          <p role="status">Opening your last workspace…</p>
          <span className="splash-activity" aria-hidden="true" />
        </section>
        {syncIndicator && <div className="workspace-notifications">{syncIndicator}</div>}
        {renderSyncProgressOverlay()}
      </main>
    );
  }

  if (mode === "workspace" && workspace) {
    function renderSearchControl() {
      const appleKeyboard = /Mac|iPhone|iPad/.test(navigator.userAgent);
      const shortcut = appleKeyboard ? "⌘K" : "Ctrl+K";
      return (
        <button
          className="window-control-button workspace-sidebar-control-button"
          type="button"
          aria-label="Search"
          aria-haspopup="dialog"
          aria-keyshortcuts={appleKeyboard ? "Meta+K" : "Control+K"}
          title={showDesktopWindowControls ? `Search (${shortcut})` : "Search"}
          data-no-window-drag="true"
          onClick={() => {
            setMenuOpen(false);
            setModal({ type: "search" });
          }}
        >
          <SearchIcon className="workspace-sidebar-icon" />
        </button>
      );
    }

    function renderSidebarToggleControl() {
      return (
        <button
          className="window-control-button workspace-sidebar-control-button"
          aria-expanded={!sidebarCollapsed}
          aria-controls="workspace-sidebar"
          type="button"
          aria-label={sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar"}
          title={sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar"}
          onClick={() => handleSetSidebarCollapsed(!sidebarCollapsed)}
        >
          <svg className="workspace-sidebar-icon" viewBox="0 0 16 16" aria-hidden="true">
            <rect x="2" y="3" width="12" height="10" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.2" />
            <path d="M6 3.5v9" stroke="currentColor" strokeWidth="1.2" />
            {sidebarCollapsed ? (
              <path d="M9.5 8h2.5M11 6.5 12.5 8 11 9.5" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" />
            ) : (
              <path d="M12.5 8H10M11 6.5 9.5 8 11 9.5" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" />
            )}
          </svg>
        </button>
      );
    }

    const sidebarSettings = (
      <div className="topbar-menu sidebar-settings" ref={menuRef} data-no-window-drag="true">
        <button
          className="window-control-button workspace-sidebar-control-button sidebar-settings-button"
          type="button"
          aria-label="Settings"
          aria-expanded={menuOpen}
          title="Settings"
          onClick={() => {
            setMenuOpen((open) => !open);
          }}
        >
          <svg
            className="workspace-sidebar-icon"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path
              d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"
            />
            <circle cx="12" cy="12" r="3" />
          </svg>
          Settings
        </button>
        {menuOpen && (
          <div className="topbar-settings">
            <div className="settings-group-label">Workspace</div>
            <button className="topbar-menu-item" type="button" onClick={openInfoModal}>
              Workspace info
            </button>
            <button
              className="topbar-menu-item"
              type="button"
              disabled={foregroundSync === "manual"}
              onClick={() => {
                handleSyncControlClick();
                setMenuOpen(false);
              }}
            >
              Sync
            </button>
            <button
              className="topbar-menu-item"
              type="button"
              disabled={busyAction === "find-empty" || busyAction === "remove-empty"}
              onClick={() => void openRemoveEmptyModal()}
            >
              {busyAction === "find-empty" ? "Checking..." : "Remove empty files"}
            </button>
            <div className="topbar-menu-divider" />
            <div className="settings-group-label">Preferences</div>
            <button
              className="topbar-menu-item settings-theme-row"
              type="button"
              role="switch"
              aria-checked={darkMode}
              onClick={() => setDarkMode((enabled) => !enabled)}
            >
              Dark mode
              <span className="settings-switch" aria-hidden="true" />
            </button>
            <button
              className="topbar-menu-item"
              type="button"
              onClick={() => {
                diaryPrivacy.lockDiary();
                setMenuOpen(false);
                setModal({ type: "reset_diary_pin" });
              }}
            >
              Reset diary PIN
            </button>
            <div className="topbar-menu-divider"></div>
            <button
              className="topbar-menu-item topbar-menu-item--danger"
              type="button"
              onClick={() => {
                void handleCloseWorkspace();
                setMenuOpen(false);
              }}
            >
              Close workspace
            </button>
          </div>
        )}
      </div>
    );

    function renderPanelChrome(breadcrumbItems = []) {
      return (
        <div className={isMobile || !aiChat.isOpen ? "editor-panel-chrome editor-panel-chrome--reserve-corner" : "editor-panel-chrome"} onMouseDown={handleWindowDragMouseDown}>
          <div className="editor-panel-chrome-main">
            {(sidebarCollapsed || isMobile || breadcrumbItems.length > 1) && (
              <EditorBreadcrumb items={breadcrumbItems} />
            )}
            <div className="editor-panel-drag-region" />
          </div>
          {renderWindowControls({ nativeButtons: false })}
        </div>
      );
    }

    return (
      <WorkspaceContext.Provider value={workspace.root_path}>
        <NoteNavigationContext.Provider value={noteNavigation}>
        <main className="app-shell app-shell--workspace" style={mobileViewportStyle}>
          <div className="workspace-layout" inert={modal?.type === "reset_diary_pin" ? "" : undefined}>
          <div className={`workspace-corner-controls${showDesktopWindowControls ? " workspace-corner-controls--native" : ""}${aiChat.isOpen ? " workspace-corner-controls--chat-open" : ""}`}>
            {renderWindowControls({ showWorkspaceControls: false, showAiToggle: !aiChat.isOpen })}
          </div>
          <section className="workspace-shell">
            <div className={`workspace-notifications${isKeyboardVisible ? " workspace-notifications--keyboard-visible" : ""}`}>
              {visibleError ? (
                <div className="snackbar" role="alert" aria-live="assertive">
                  <span>{formatError(visibleError)}</span>
                  <button
                    className="snackbar-dismiss"
                    type="button"
                    aria-label="Dismiss error"
                    onClick={() => { setActionError(null); setStartupError(null); }}
                  >
                    Dismiss
                  </button>
                </div>
              ) : notice ? (
                <div className="snackbar" role="status" aria-live="polite">
                  <span>{notice.message}</span>
                  <button
                    className="snackbar-dismiss"
                    type="button"
                    aria-label="Dismiss notification"
                    onClick={() => setNotice(null)}
                  >
                    Dismiss
                  </button>
                </div>
              ) : null}
              {syncIndicator}
              {syncConflicts.length > 0 && (
                <button className="sync-conflict-button" type="button" onClick={openSyncConflictsModal}>
                  Conflict
                </button>
              )}
            </div>

            <div
              ref={aiWorkspaceBodyRef}
              className={`workspace-body${isMobile ? " workspace-body--mobile" : ""}${sidebarCollapsed ? " workspace-body--sidebar-collapsed" : ""}${isKeyboardVisible ? " workspace-body--keyboard-visible" : ""}${aiChat.isOpen ? aiSplit ? " workspace-body--chat-split" : " workspace-body--chat" : ""}${isMobile && aiChat.isOpen ? " workspace-body--chat-mobile" : ""}`}
              style={{
                "--ai-split-width": `${aiSplitWidth}px`,
                "--workspace-sidebar-width": sidebarCollapsed
                  ? `${SIDEBAR_COLLAPSED_WIDTH_PX}px`
                  : Number.isFinite(sidebarWidth)
                    ? `${sidebarWidth}px`
                    : undefined,
              }}
            >
              {isMobile && (
                <>
                  <div
                    className="mobile-panel-backdrop mobile-panel-backdrop--sidebar"
                    aria-hidden="true"
                    onClick={() => handleSetSidebarCollapsed(true)}
                  />
                  <div className="mobile-panel-backdrop mobile-panel-backdrop--chat" aria-hidden="true" />
                </>
              )}
              <div className="workspace-sidebar-controls" data-no-window-drag="true">
                {renderSidebarToggleControl()}
                {renderSearchControl()}
              </div>
              <StreamWorkspace
                streamSelection={streamSelection}
                selectedStreamDate={selectedStreamDate}
                isMobile={isMobile}
                isKeyboardVisible={isKeyboardVisible}
                orderedStreamNames={orderedStreamNames}
                dualStreamNames={dualStreamNames}
                streamPagesByDate={streamPagesByDate}
                regularPages={regularPages}
                streamReloads={streamReloads}
                diaryPrivacy={diaryPrivacy}
                hideEmptyDates={hideEmptyStreamDates}
                onSidebarWidthChange={(width) => {
                  setSidebarCollapsed(false);
                  setSidebarWidth(width);
                }}
                sidebarCollapsed={sidebarCollapsed}
                onWindowDrag={handleWindowDragMouseDown}
                sidebarSettings={sidebarSettings}
                panelChrome={renderPanelChrome}
                pageSidebarContent={
                  <div className="sidebar-section sidebar-section--pages">
                    <div className="section-heading">
                      <h2>Pages</h2>
                      <button
                        type="button"
                        className="stream-add-btn"
                        title="New page"
                        onClick={openNewPage}
                      >
                        <svg viewBox="0 0 10 10" width="10" height="10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
                          <path d="M5 1v8M1 5h8" />
                        </svg>
                      </button>
                    </div>

                    <div className="sidebar-section-scroll">
                      {regularPages.length === 0 ? (
                        <button className="first-page-action" type="button" onClick={openNewPage}>
                          Create your first page
                        </button>
                      ) : (
                        <PageTree
                          nodes={pageTree}
                          expandedPageIds={expandedPageIds}
                          selectedPageId={selectedPageId}
                          onSelectPage={handleSelectPage}
                          onTogglePageTree={handleTogglePageTree}
                          pageMenuOpenId={pageMenuOpenId}
                          onPageMenuToggle={(id) => setPageMenuOpenId((prev) => (prev === id ? null : id))}
                          onRename={openRenameModal}
                          onMove={openMoveModal}
                          onDelete={openDeleteModal}
                          onAddSubpage={(parentPageId) => {
                            setRenameValue("");
                            setModal({ type: "new_page", parentPageId });
                          }}
                          dragState={dragState?.active ? dragState : null}
                          onDragItemPointerDown={handleDragItemPointerDown}
                          onDragItemTouchStart={handleDragItemTouchStart}
                        />
                      )}
                    </div>
                  </div>
                }
                editorInert={isMobile && aiChat.isOpen}
                fallbackEditor={
                  <section
                    className={`editor-panel${isKeyboardVisible ? " editor-panel--keyboard-visible" : ""}`}
                    inert={isMobile && aiChat.isOpen ? "" : undefined}
                  >
                    {renderPanelChrome(loadedPage ? breadcrumbItemsForPageId(loadedPage.page_id) : [])}
                    <div className={`editor-panel-scroll${isKeyboardVisible ? " editor-panel-scroll--keyboard-visible" : ""}`}>
                      {loadedPage ? (
                        <div className="editor-panel-content">
                          {loadedPageIsRegular ? (
                            <form
                              className="editor-title-form"
                              onSubmit={(event) => {
                                event.preventDefault();
                                void handleEditorRenameSave();
                              }}
                              onBlur={(event) => {
                                if (busyAction === "rename") return;
                                const nextFocused = event.relatedTarget;
                                if (nextFocused instanceof Node && event.currentTarget.contains(nextFocused)) {
                                  return;
                                }
                                resetEditorRenameValue();
                              }}
                            >
                              <input
                                ref={editorTitleInputRef}
                                className="editor-title-input"
                                type="text"
                                value={editorRenameValue}
                                size={Math.max(editorRenameValue.length, 1)}
                                onFocus={() => setActionError(null)}
                                onChange={(event) => setEditorRenameValue(event.target.value)}
                                onKeyDown={(event) => {
                                  if (event.key === "Escape") {
                                    event.preventDefault();
                                    resetEditorRenameValue();
                                    editorTitleInputRef.current?.blur();
                                  }
                                }}
                              />
                              <div className="editor-title-actions">
                                <button
                                  className="stream-create-action editor-title-action"
                                  type="submit"
                                  aria-label="Save title"
                                  title="Save title"
                                  disabled={
                                    busyAction === "rename" ||
                                    !editorRenameValue.trim() ||
                                    editorRenameValue.trim() === pageLeafName(loadedPage.page_id)
                                  }
                                >
                                  <svg viewBox="0 0 16 16" width="13" height="13" fill="none" aria-hidden="true">
                                    <path
                                      d="M3 8.5 6.25 11.75 13 5"
                                      stroke="currentColor"
                                      strokeWidth="1.8"
                                      strokeLinecap="round"
                                      strokeLinejoin="round"
                                    />
                                  </svg>
                                </button>
                                <button
                                  className="stream-create-action editor-title-action"
                                  type="button"
                                  aria-label="Cancel title edit"
                                  title="Cancel title edit"
                                  onClick={() => {
                                    resetEditorRenameValue();
                                    editorTitleInputRef.current?.blur();
                                  }}
                                  disabled={busyAction === "rename"}
                                >
                                  <svg viewBox="0 0 16 16" width="13" height="13" fill="none" aria-hidden="true">
                                    <path
                                      d="M4 4 12 12M12 4 4 12"
                                      stroke="currentColor"
                                      strokeWidth="1.8"
                                      strokeLinecap="round"
                                    />
                                  </svg>
                                </button>
                              </div>
                            </form>
                          ) : (
                            <h1 className="editor-title-static">
                              {loadedPage.title || pageLeafName(loadedPage.page_id) || loadedPage.page_id}
                            </h1>
                          )}
                          <div className="editor-page-body" onPointerDown={handlePageEditorWrapperPointerDown}>
                            <Editor
                              pageId={loadedPageId}
                              text={selectedPageText}
                              revision={selectedPageRevision}
                              key={loadedPageId}
                              pages={regularPages}
                              onNavigate={handleNavigateToPageId}
                              onConflict={() => void handleEditorConflict()}
                              onPersisted={handlePagePersisted}
                              onStaleSnapshot={() => refreshSyncedFileRef.current({
                                root: workspace.root_path.replaceAll("\\", "/"),
                                page_id: loadedPageId,
                              })}
                              focusEditorRef={pageEditorFocusRef}
                            />
                          </div>
                          {loadedPageIsRegular ? (
                            <LinkedReferences
                              entries={linkedRefs}
                              loading={!currentReferences}
                              failed={currentReferences?.failed}
                              pages={pages}
                              diaryPrivacy={diaryPrivacy}
                              onNavigate={handleNavigateToPageId}
                              onReload={() => loadPageLinkedRefs(loadedPageId, flushSync)}
                              onNotice={(message) => showNotice(message, "linked_refs_reload")}
                            />
                          ) : null}
                        </div>
                      ) : null}
                    </div>
                  </section>
                }
                onSelectStreamDual={handleSelectStreamDual}
                onSelectStreamSingle={handleSelectStreamSingle}
                onCreateStream={handleCreateStream}
                onDeleteStream={handleDeleteStream}
                onRenameStream={openRenameStreamModal}
                onReorderStreams={handleReorderStreams}
                onNavigatePage={handleNavigateToPageId}
                onError={(error) => setActionError(normalizeError(error))}
                onRefresh={() => void refreshStreamWorkspace(true)}
              />
              {aiSplit && (
                <div
                  className="ai-chat-separator"
                  role="separator"
                  tabIndex={0}
                  aria-label="AI chat width"
                  aria-controls="ai-chat-panel"
                  aria-orientation="vertical"
                  aria-valuemin={320}
                  aria-valuemax={aiMaxWidth}
                  aria-valuenow={aiSplitWidth}
                  onPointerDown={(event) => {
                    if (event.button !== 0) return;
                    event.currentTarget.setPointerCapture(event.pointerId);
                  }}
                  onPointerMove={(event) => {
                    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
                      resizeAiChat(aiWorkspaceBodyRef.current.getBoundingClientRect().right - event.clientX);
                    }
                  }}
                  onKeyDown={(event) => {
                    const widths = {
                      ArrowLeft: aiSplitWidth + 24,
                      ArrowRight: aiSplitWidth - 24,
                      Home: 320,
                      End: aiMaxWidth,
                    };
                    if (!Object.hasOwn(widths, event.key)) return;
                    event.preventDefault();
                    resizeAiChat(widths[event.key]);
                  }}
                />
              )}
              {isMobile || aiChat.isOpen ? (
                <AiChatPanel
                  key={workspace.root_path}
                  isOpen={aiChat.isOpen}
                  isMobile={isMobile}
                  contextSpec={aiChat.contextSpec}
                  openingContextSpec={buildAiChatContextSpec(selection, dualStreamNames)}
                  scopeOptions={[
                    ...orderedStreamNames.map((name) => ({ label: name, spec: { kind: "stream_single", stream_name: name } })),
                    ...(dualStreamNames.length >= 2 ? [{ label: dualStreamNames.slice(0, 2).join(" + "), spec: { kind: "stream_dual", stream_names: dualStreamNames.slice(0, 2) } }] : []),
                    ...regularPages.map((page) => ({ label: page.page_id.replace(/^pages:/, "").replaceAll("/", " / "), spec: { kind: "page", page_id: page.page_id } })),
                  ]}
                  stopping={aiChat.stopping}
                  requestReady={aiChat.requestReady}
                  onSaveToNote={handleSaveAiChatNote}
                  responseStatus={aiChat.responseStatus}
                  canRetry={Boolean(aiChat.error && aiChat.retryMessage)}
                  onStop={() => void handleStopAiChat()}
                  onRetry={() => void handleSubmitAiChat(null, true)}
                  isPrivate={aiChat.isPrivate}
                  sessions={aiChat.sessions}
                  activeSessionId={aiChat.sessionId}
                  previewSummary={aiChat.previewSummary}
                  truncated={aiChat.truncated}
                  messages={aiChat.messages}
                  sources={aiChat.sources}
                  onOpenSource={handleOpenAiSource}
                  draft={aiChat.draft}
                  apiKey={aiChat.apiKey}
                  keyLoading={aiChatKeyLoading}
                  keyError={aiChatKeyError}
                  model={aiChatModel}
                  models={aiChatModels}
                  modelError={aiChatModelError}
                  loadingSession={aiChat.loadingSession}
                  sending={aiChat.sending}
                  error={aiChat.error}
                  onWindowDrag={showDesktopWindowControls ? handleWindowDragMouseDown : undefined}
                  canSplit={canSplitAi}
                  split={aiSplit}
                  onToggleSplit={() => setAiSplitRequested(!aiSplit)}
                  historyState={aiHistoryState}
                  onRefreshHistory={() => void refreshAiChatSessions()}
                  onRefreshModels={() => setAiModelRefresh((count) => count + 1)}
                  onOpenNote={(pageId) => {
                    handleCloseAiChat();
                    handleNavigateToPageId(pageId);
                  }}
                  onClose={handleCloseAiChat}
                  onNewChat={(scope, preserveDraft) => void handleNewAiChat(scope, preserveDraft)}
                  onNewPrivateChat={(scope, preserveDraft) => void handleNewPrivateAiChat(scope, preserveDraft)}
                  onSelectSession={(sessionId) => void handleSelectAiChatSession(sessionId)}
                  onDeleteSession={(sessionId) => void handleDeleteAiChatSession(sessionId)}
                  onDraftChange={(draft) => setAiChat((current) => ({ ...current, draft }))}
                  onApiKeyChange={handleAiChatApiKeyChange}
                  onModelChange={handleAiChatModelChange}
                  onSubmit={(event) => void handleSubmitAiChat(event)}
                />
              ) : null}
            </div>

            {dragState?.active ? (
              <div
                className="page-tree-drag-ghost"
                style={{
                  left: dragState.clientX + 14,
                  top: dragState.clientY + 14,
                }}
              >
                <span className="page-tree-drag-ghost-title">{dragState.sourceLabel}</span>
              </div>
            ) : null}
          </section>

          </div>

            {modal?.type === "search" && (
              <WorkspaceSearch
                key={workspace.root_path}
                diaryLocked={diaryPrivacy.diaryBlurEnabled}
                workspacePages={pages}
                onClose={closeModal}
                onOpen={openSearchResult}
              />
            )}

            {modal && modal.type !== "search" && (
              <div className="modal-overlay" onClick={closeModal}>
                <div
                  className={`modal${modal.type === "sync-setup" || modal.type === "sync-conflicts" ? " modal--sync" : ""}${modal.type === "remove_empty" ? " modal--remove-empty" : ""}`}
                  onClick={(e) => e.stopPropagation()}
                  role={modal.type === "reset_diary_pin" ? "dialog" : undefined}
                  aria-modal={modal.type === "reset_diary_pin" ? true : undefined}
                  aria-labelledby={modal.type === "reset_diary_pin" ? "diary-pin-reset-title" : undefined}
                >
                {modal.type === "reset_diary_pin" && (
                  <DiaryPinReset
                    onCancel={closeModal}
                    onComplete={() => {
                      setModal(null);
                      showNotice("Diary PIN reset. Use your new PIN to unlock the diary.", "diary_pin_reset");
                    }}
                    busy={resettingDiaryPin}
                    onBusyChange={setResettingDiaryPin}
                  />
                )}
                {modal.type === "rename" && (
                  <>
                    <h3>Rename page</h3>
                    <div className="field">
                      <input
                        type="text"
                        value={renameValue}
                        onChange={(e) => setRenameValue(e.target.value)}
                        autoFocus
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void handleConfirmRename(renameValue);
                          }
                          if (e.key === "Escape") {
                            closeModal();
                          }
                        }}
                      />
                    </div>
                    <div className="modal-actions">
                      <button
                        className="secondary-button"
                        type="button"
                        onClick={closeModal}
                      >
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={
                          !renameValue.trim() ||
                          renameValue.trim() === pageLeafName(modal.pageId)
                        }
                        onClick={() => void handleConfirmRename(renameValue)}
                      >
                        {busyAction === "rename" ? "Renaming..." : "Rename"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "rename_stream" && (
                  <>
                    <h3>Rename stream</h3>
                    <div className="field">
                      <input
                        type="text"
                        value={renameValue}
                        onChange={(e) => setRenameValue(e.target.value)}
                        autoFocus
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void handleConfirmRenameStream(renameValue);
                          }
                          if (e.key === "Escape") {
                            closeModal();
                          }
                        }}
                      />
                    </div>
                    <div className="modal-actions">
                      <button className="secondary-button" type="button" onClick={closeModal}>
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={
                          busyAction === "rename_stream" ||
                          !renameValue.trim() ||
                          renameValue.trim() === modal.streamName
                        }
                        onClick={() => void handleConfirmRenameStream(renameValue)}
                      >
                        {busyAction === "rename_stream" ? "Renaming..." : "Rename"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "move" && (
                  <>
                    <h3>Move page</h3>
                    <p className="modal-hint">
                      Choose a new parent for <strong>{pageLabel(regularPages.find((p) => p.page_id === modal.pageId) ?? { page_id: modal.pageId })}</strong>
                    </p>
                    <div className="modal-tree-wrap">
                      <button
                        className={
                          moveTarget === ""
                            ? "page-tree-row page-tree-row--picked"
                            : "page-tree-row"
                        }
                        type="button"
                        style={{ "--page-tree-depth": 0 }}
                        onClick={() => setMoveTarget("")}
                      >
                        <span className="page-tree-toggle page-tree-toggle--placeholder" aria-hidden="true" />
                        <span className="page-tree-item" style={{ textAlign: "left" }}>
                          <span className="page-tree-title">Root (no parent)</span>
                        </span>
                      </button>
                      <PageTree
                        nodes={pageTree}
                        expandedPageIds={expandedPageIds}
                        onTogglePageTree={handleTogglePageTree}
                        pickerMode
                        pickerValue={moveTarget}
                        onPickerSelect={setMoveTarget}
                        disabledIds={new Set([
                          modal.pageId,
                          ...regularPages
                            .filter((p) => p.page_id.startsWith(modal.pageId + "/"))
                            .map((p) => p.page_id),
                        ])}
                        dragState={null}
                      />
                    </div>
                    <div className="modal-actions">
                      <button
                        className="secondary-button"
                        type="button"
                        onClick={closeModal}
                      >
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={busyAction === "move"}
                        onClick={() => void handleConfirmMove(moveTarget)}
                      >
                        {busyAction === "move" ? "Moving..." : "Move"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "new_page" && (
                  <>
                    <h3>{modal.parentPageId ? "New subpage" : "New page"}</h3>
                    <div className="field">
                      <input
                        type="text"
                        value={renameValue}
                        placeholder="Page name"
                        onChange={(e) => setRenameValue(e.target.value)}
                        autoFocus
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void handleCreatePage(renameValue, modal.parentPageId);
                          }
                          if (e.key === "Escape") {
                            closeModal();
                          }
                        }}
                      />
                    </div>
                    <div className="modal-actions">
                      <button
                        className="secondary-button"
                        type="button"
                        onClick={closeModal}
                      >
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={busyAction === "create" || !renameValue.trim()}
                        onClick={() => void handleCreatePage(renameValue, modal.parentPageId)}
                      >
                        {busyAction === "create" ? "Creating..." : "Create"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "merge_page" && (
                  <>
                    <h3>Merge page</h3>
                    <p>
                      <strong>{modal.sourceTitle}</strong> will be appended to{" "}
                      <strong>{modal.targetTitle}</strong>, all references updated, and the
                      original page deleted. This cannot be undone.
                    </p>
                    <div className="modal-actions">
                      <button className="secondary-button" type="button" onClick={closeModal}>
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={busyAction === "merge"}
                        onClick={() => void handleConfirmMergePage()}
                      >
                        {busyAction === "merge" ? "Merging..." : "Merge"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "sync-conflicts" && (
                  <>
                    <h3>Sync conflicts</h3>
                    <div className="sync-panel">
                      {syncStatus?.last_error ? (
                        <p className="modal-hint sync-error">{syncStatus.last_error}</p>
                      ) : null}
                      {syncConflicts.length > 0 ? (
                        <div className="sync-conflicts">
                          <div className="sync-conflict-toolbar">
                            <span>{syncConflicts.length} conflict{syncConflicts.length === 1 ? "" : "s"}</span>
                            <div>
                              <button
                                className="secondary-button"
                                type="button"
                                disabled={busyAction === "resolve-sync"}
                                onClick={() => void resolveAllSyncConflicts("use_local")}
                              >
                                Use local for all
                              </button>
                              <button
                                className="secondary-button"
                                type="button"
                                disabled={busyAction === "resolve-sync"}
                                onClick={() => void resolveAllSyncConflicts("use_remote")}
                              >
                                Use remote for all
                              </button>
                            </div>
                          </div>
                          <div className="modal-list sync-conflict-list">
                            {syncConflicts.map((conflict) => (
                              <button
                                key={conflict.path}
                                className="sync-conflict-row"
                                type="button"
                                onClick={() => void loadSyncConflictDetail(conflict.path)}
                              >
                                <span>{syncPathLabel(conflict.path)}</span>
                                <small>{conflict.message}</small>
                              </button>
                            ))}
                          </div>
                          {syncConflictDetail ? (
                            <div className="sync-diff">
                              <div className="sync-diff-head">
                                <strong>{syncPathLabel(syncConflictDetail.path)}</strong>
                                <div>
                                  <button
                                    className="secondary-button"
                                    type="button"
                                    disabled={busyAction === "resolve-sync" || syncConflictDetail.local_invalid || (syncConflictDetail.local_deleted && syncConflictDetail.remote_invalid)}
                                    onClick={() => void resolveSyncConflict(syncConflictDetail.path, "use_local")}
                                  >
                                    {syncConflictDetail.local_deleted && syncConflictDetail.path.startsWith("uniseq/ai/") ? "Delete remote file" : "Use local"}
                                  </button>
                                  {/^uniseq\/ai\/sessions\/[^/]+\.json$/.test(syncConflictDetail.path) &&
                                    !syncConflictDetail.local_deleted && !syncConflictDetail.local_invalid &&
                                    syncConflictDetail.remote_version != null && !syncConflictDetail.remote_invalid && (
                                    <button className="secondary-button" type="button" disabled={busyAction === "resolve-sync"}
                                      onClick={() => void resolveSyncConflict(syncConflictDetail.path, "keep_both_chats")}>
                                      Keep both chats
                                    </button>
                                  )}
                                  <button
                                    className="primary-button"
                                    type="button"
                                    disabled={busyAction === "resolve-sync" || syncConflictDetail.remote_invalid}
                                    onClick={() => void resolveSyncConflict(syncConflictDetail.path, "use_remote")}
                                  >
                                    {syncConflictDetail.remote_version == null ? "Delete local file" : "Use remote"}
                                  </button>
                                </div>
                              </div>
                              {syncConflictDetail.remote_version == null ? (
                                <p className="modal-hint">The remote file was deleted. Keep your local changes or delete this file here too.</p>
                              ) : (
                                <SyncConflictComparison
                                  key={syncConflictDetail.path}
                                  local={syncConflictDetail.local_content}
                                  remote={syncConflictDetail.remote_content}
                                />
                              )}
                            </div>
                          ) : null}
                        </div>
                      ) : (
                        <p className="modal-hint">No conflicts.</p>
                      )}
                      <div className="modal-actions">
                        <button className="secondary-button" type="button" onClick={closeModal}>
                          Close
                        </button>
                      </div>
                    </div>
                  </>
                )}

                {modal.type === "sync-setup" && (
                  <>
                    <h3>{syncStatus?.sync_root_url ? "Sync provider" : "Setup remote"}</h3>
                    <div className="sync-panel">
                      {syncStatus?.sync_root_url ? (
                        <>
                          <div className="sync-summary">
                            <div>
                              <span>Status</span>
                              <strong>{syncStatusLabel(syncStatus)}</strong>
                            </div>
                            <div>
                              <span>Provider</span>
                              <strong>{syncProviderLabel(syncStatus.provider)}</strong>
                            </div>
                            <div>
                              <span>Auth</span>
                              <strong>
                                {syncStatus.auth?.kind === "bearer"
                                  ? syncStatus.auth.has_bearer_token ? "Bearer token" : "Bearer token missing"
                                  : "None"}
                              </strong>
                            </div>
                            <div>
                              <span>Workspace</span>
                              <strong title={syncStatus.remote_workspace_url ?? ""}>
                                {syncStatus.remote_workspace_name ?? syncStatus.remote_workspace_id}
                              </strong>
                            </div>
                            <div>
                              <span>Background loop</span>
                              <strong>{syncStatus.background_loop_running ? "Running" : "Stopped"}</strong>
                            </div>
                          </div>
                          <div className="modal-actions modal-actions--inline-start">
                            <button
                              className="secondary-button"
                              type="button"
                              disabled={busyAction === "sync-toggle"}
                              onClick={() => void setWorkspaceSyncEnabled(!syncStatus.enabled)}
                            >
                              {syncStatus.enabled ? "Disable sync" : "Enable sync"}
                            </button>
                          </div>
                        </>
                      ) : null}
                      <form className="sync-setup-form" onSubmit={handleConfigureSync}>
                        {renderRemoteSetupFields("sync-setup")}
                        <div className="modal-actions">
                          <button className="secondary-button" type="button" onClick={closeModal}>
                            Cancel
                          </button>
                          <button className="primary-button" type="submit" disabled={remoteDisabled}>
                            {busyAction === "configure-sync" ? "Connecting..." : syncStatus?.sync_root_url ? "Reconnect" : "Connect"}
                          </button>
                        </div>
                      </form>
                    </div>
                  </>
                )}

                {modal.type === "info" && (
                  <>
                    <h3>Info</h3>
                    <div className="topbar-menu-info">
                      <div className="topbar-menu-section-label">Workspace</div>
                      <div className="topbar-menu-info-row">
                        <span>Workspace</span>
                        <span>{currentWorkspaceName || "Unknown"}</span>
                      </div>
                      <div className="topbar-menu-path">{workspace.root_path}</div>
                      <div className="topbar-menu-info-row">
                        <span>Pages</span>
                        <span>{pages.length}</span>
                      </div>
                      <div className="topbar-menu-info-row">
                        <span>Streams</span>
                        <span>{streamNames.length}</span>
                      </div>
                      <div className="topbar-menu-divider"></div>
                      <div className="topbar-menu-section-label">Runtime</div>
                      <div className="topbar-menu-info-row">
                        <span>Watcher</span>
                        <span>{workspace.watcher_status.mode ?? "starting"}</span>
                      </div>
                      <div className="topbar-menu-divider"></div>
                      <div className="topbar-menu-section-label">Sync</div>
                      <div className="topbar-menu-info-row">
                        <span>Sync</span>
                        <span>{syncStatusLabel(syncStatus)}</span>
                      </div>
                      <div className="topbar-menu-info-row">
                        <span>Sync enabled</span>
                        <span>{syncStatus?.enabled ? "Yes" : "No"}</span>
                      </div>
                      <div className="topbar-menu-info-row">
                        <span>Background loop</span>
                        <span>{syncStatus?.background_loop_running ? "Running" : "Stopped"}</span>
                      </div>
                      <button
                        className="topbar-menu-info-row topbar-menu-info-row--button"
                        type="button"
                        onClick={openSyncSetupModal}
                      >
                        <span>Provider</span>
                        <span>{syncStatus?.sync_root_url ? syncProviderLabel(syncStatus.provider) : "Setup remote"}</span>
                      </button>
                      {remoteState.loggedInEmail ? (
                        <div className="topbar-menu-info-row">
                          <span>Login email</span>
                          <span>{remoteState.loggedInEmail}</span>
                        </div>
                      ) : null}
                      {syncStatus?.remote_workspace_name ? (
                        <div className="topbar-menu-info-row">
                          <span>Remote workspace</span>
                          <span title={syncStatus.remote_workspace_url ?? ""}>{syncStatus.remote_workspace_name}</span>
                        </div>
                      ) : null}
                      {syncStatus?.auth ? (
                        <div className="topbar-menu-info-row">
                          <span>Auth</span>
                          <span>
                            {syncStatus.auth.kind === "bearer"
                              ? syncStatus.auth.has_bearer_token ? "Bearer token" : "Bearer missing"
                              : "None"}
                          </span>
                        </div>
                      ) : null}
                      {syncStatus?.sync_root_url ? (
                        <div className="topbar-menu-path">{syncStatus.sync_root_url}</div>
                      ) : null}
                      {syncStatus?.last_synced_at ? (
                        <div className="topbar-menu-info-row">
                          <span>Last synced</span>
                          <span>{formatUnixTimestamp(syncStatus.last_synced_at)}</span>
                        </div>
                      ) : null}
                      {syncConflicts.length > 0 ? (
                        <button
                          className="topbar-menu-info-row topbar-menu-info-row--button"
                          type="button"
                          onClick={openSyncConflictsModal}
                        >
                          <span>Conflicts</span>
                          <span>{syncConflicts.length}</span>
                        </button>
                      ) : null}
                      {syncStatus?.last_error ? (
                        <div className="topbar-menu-info-row">
                          <span>Error</span>
                          <span title={syncStatus.last_error}>{syncStatus.last_error}</span>
                        </div>
                      ) : null}
                    </div>
                    <div className="modal-actions">
                      {remoteState.provider === "uniseq" && remoteState.loggedInEmail ? (
                        <button
                          className="secondary-button secondary-button--danger"
                          type="button"
                          disabled={busyAction === "delete-remote-account"}
                          onClick={() => void handleDeleteRemoteAccount()}
                        >
                          {busyAction === "delete-remote-account" ? "Deleting..." : "Delete account"}
                        </button>
                      ) : null}
                      <button className="secondary-button" type="button" onClick={closeModal}>
                        Close
                      </button>
                    </div>
                    {remoteState.provider === "uniseq" && remoteState.loggedInEmail ? (
                      <p className="modal-hint">Deletes cloud data only. Local workspace stays unsynced.</p>
                    ) : null}
                  </>
                )}

                {modal.type === "delete" && (
                  <>
                    <h3>Delete page</h3>
                    <p>
                      Delete <strong>{pageLabel(regularPages.find((p) => p.page_id === modal.pageId) ?? { page_id: modal.pageId })}</strong> and all its subpages? This cannot be undone.
                    </p>
                    <div className="modal-actions">
                      <button
                        className="secondary-button"
                        type="button"
                        onClick={closeModal}
                      >
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={busyAction === "delete"}
                        onClick={() => void handleConfirmDelete()}
                      >
                        {busyAction === "delete" ? "Deleting..." : "Delete"}
                      </button>
                    </div>
                  </>
                )}

                {modal.type === "remove_empty" && (
                  <>
                    <h3>Remove empty</h3>
                    <p>
                      {modal.pages.length === 0
                        ? "No empty markdown files were found."
                        : `Review ${modal.pages.length} empty ${modal.pages.length === 1 ? "file" : "files"} before deleting them.`}
                    </p>
                    <div className="modal-list">
                      {modal.pages.length === 0 ? (
                        <p className="modal-hint">No empty regular pages or stream files.</p>
                      ) : (
                        modal.pages.map((page) => {
                          const streamName = readStreamName(page.location);
                          return (
                            <div key={page.page_id} className="modal-list-item modal-list-item--static">
                              <div className="modal-list-item-title">
                                <span className="modal-list-badge">{streamName ? "Stream" : "Page"}</span>
                                <strong>{pageLabel(page)}</strong>
                              </div>
                            </div>
                          );
                        })
                      )}
                    </div>
                    <div className="modal-actions">
                      <button className="secondary-button" type="button" onClick={closeModal}>
                        Cancel
                      </button>
                      <button
                        className="primary-button"
                        type="button"
                        disabled={busyAction === "remove-empty" || modal.pages.length === 0}
                        onClick={() => void handleConfirmRemoveEmpty()}
                      >
                        {busyAction === "remove-empty" ? "Removing..." : "Delete empty"}
                      </button>
                    </div>
                  </>
                )}
              </div>
            </div>
          )}

          {isKeyboardVisible && !aiChat.isOpen && !diaryPrivacy.request && modal?.type !== "reset_diary_pin" && (
            <MobileKeyboardBar keyboardHeight={keyboardHeight} />
          )}
          {renderSyncProgressOverlay()}
        </main>
        </NoteNavigationContext.Provider>
      </WorkspaceContext.Provider>
    );
  }

  return (
    <main className="app-shell">
      <div className="onboard-topbar" onMouseDown={handleWindowDragMouseDown}>
        {renderWindowControls({ showWorkspaceControls: false })}
      </div>
      <section className="hero-panel minimal-panel">
        <img src="/uniseq.svg" alt="Uniseq" className="onboard-logo" />

        {visibleError ? (
          <div className="snackbar" role="alert" aria-live="assertive">
            <span>{formatError(visibleError)}</span>
            <button
              className="snackbar-dismiss"
              type="button"
              aria-label="Dismiss error"
              onClick={() => { setActionError(null); setStartupError(null); }}
            >
              Dismiss
            </button>
          </div>
        ) : null}

        {isMobile ? (
          <>
            <div className="onboard-tabs" role="tablist">
              <button
                className={`onboard-tab${onboardingTab !== "remote" ? " onboard-tab--active" : ""}`}
                type="button"
                role="tab"
                aria-selected={onboardingTab !== "remote"}
                onClick={() => setOnboardingTab("create")}
              >
                Start Locally
              </button>
              <button
                className={`onboard-tab${onboardingTab === "remote" ? " onboard-tab--active" : ""}`}
                type="button"
                role="tab"
                aria-selected={onboardingTab === "remote"}
                onClick={() => setOnboardingTab("remote")}
              >
                Connect Remote
              </button>
            </div>
            <div className="onboard-panel">
              {onboardingTab === "remote" ? (
                renderOpenRemoteForm()
              ) : (
                <button
                  className="primary-button"
                  type="button"
                  onClick={handleOpenDefaultWorkspace}
                  disabled={busyAction === "open"}
                >
                  {busyAction === "open" ? "Opening..." : "Open Workspace"}
                </button>
              )}
            </div>
          </>
        ) : (
          <>
            <div className="onboard-tabs" role="tablist">
              <button
                className={`onboard-tab${onboardingTab === "create" ? " onboard-tab--active" : ""}`}
                type="button"
                role="tab"
                aria-selected={onboardingTab === "create"}
                onClick={() => setOnboardingTab("create")}
              >
                Create Local
              </button>
              <button
                className={`onboard-tab${onboardingTab === "open" ? " onboard-tab--active" : ""}`}
                type="button"
                role="tab"
                aria-selected={onboardingTab === "open"}
                onClick={() => setOnboardingTab("open")}
              >
                Open Local
              </button>
              <button
                className={`onboard-tab${onboardingTab === "remote" ? " onboard-tab--active" : ""}`}
                type="button"
                role="tab"
                aria-selected={onboardingTab === "remote"}
                onClick={() => setOnboardingTab("remote")}
              >
                Remote workspace
              </button>
            </div>

            <div className="onboard-panel">
              {onboardingTab === "open" ? (
                <button
                  className="primary-button"
                  type="button"
                  onClick={handleOpenWorkspace}
                  disabled={busyAction === "open"}
                >
                  {busyAction === "open" ? "Opening..." : "Choose folder"}
                </button>
              ) : onboardingTab === "remote" ? (
                renderOpenRemoteForm()
              ) : (
                <form className="create-form" onSubmit={handleCreateWorkspace}>
                  <div className="field">
                    <span>Location</span>
                    <div className="inline-field">
                      <input
                        type="text"
                        value={createState.parentPath}
                        readOnly
                        placeholder="Parent folder"
                        title={createState.parentPath}
                      />
                      <button
                        className="primary-button"
                        type="button"
                        onClick={handleChooseCreateParent}
                        disabled={busyAction === "pick-parent"}
                      >
                        {busyAction === "pick-parent" ? "Choosing..." : "Browse"}
                      </button>
                    </div>
                  </div>
                  <div className="field">
                    <span>Workspace name</span>
                    <input
                      type="text"
                      value={createState.folderName}
                      onChange={(event) =>
                        setCreateState((current) => ({
                          ...current,
                          folderName: event.target.value,
                        }))
                      }
                      placeholder="My Notes"
                    />
                  </div>
                  <button className="primary-button" type="submit" disabled={createDisabled}>
                    {busyAction === "create" ? "Creating..." : "Create"}
                  </button>
                </form>
              )}
            </div>
          </>
        )}
      </section>
      {renderSyncProgressOverlay()}
    </main>
  );
}


