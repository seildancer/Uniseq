import { readStreamName } from "./streamWorkspace.js";

const STORAGE_KEY_PREFIX = "workspaceNavigation:";

function workspaceNavigationKey(rootPath) {
  const isWindowsPath = /^[a-z]:[\\/]|^\\\\/i.test(rootPath);
  const normalizedPath = isWindowsPath
    ? rootPath.replaceAll("\\", "/").replace(/^[a-z]:/i, (drive) => drive.toUpperCase())
    : rootPath;
  return STORAGE_KEY_PREFIX + normalizedPath;
}

function isStreamDate(dateName) {
  if (typeof dateName !== "string" || !/^\d{4}_\d{2}_\d{2}$/.test(dateName)) return false;

  const isoDate = dateName.replaceAll("_", "-");
  const date = new Date(isoDate + "T00:00:00.000Z");
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === isoDate;
}

export function readWorkspaceNavigation(storage, rootPath, pages, streamNames, defaultSelection) {
  const fallback = { selection: defaultSelection, lastStreamDate: defaultSelection.dateName };

  try {
    const { selection, lastStreamDate } = JSON.parse(storage.getItem(workspaceNavigationKey(rootPath))) ?? {};
    if (selection?.kind === "page" && typeof selection.pageId === "string" && selection.pageId) {
      const exists = pages.some((page) => page.page_id === selection.pageId && !readStreamName(page.location));
      return exists ? {
        selection: { kind: "page", pageId: selection.pageId },
        lastStreamDate: isStreamDate(lastStreamDate) ? lastStreamDate : fallback.lastStreamDate,
      } : fallback;
    }

    if (!isStreamDate(selection?.dateName)) return fallback;

    const { dateName } = selection;
    if (selection.kind === "stream_single" && streamNames.includes(selection.streamName)) {
      return {
        selection: { kind: "stream_single", streamName: selection.streamName, dateName },
        lastStreamDate: dateName,
      };
    }
    if (selection.kind === "stream_dual" || selection.kind === "stream_single") {
      return { selection: { kind: "stream_dual", dateName }, lastStreamDate: dateName };
    }
  } catch {
    // Ignore malformed or unavailable local settings.
  }
  return fallback;
}

export function writeWorkspaceNavigation(storage, rootPath, selection, lastStreamDate) {
  try {
    storage.setItem(workspaceNavigationKey(rootPath), JSON.stringify({ selection, lastStreamDate }));
  } catch {
    // Navigation still works when the browser cannot save local settings.
  }
}
