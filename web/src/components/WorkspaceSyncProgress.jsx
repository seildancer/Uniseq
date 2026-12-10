import { useSyncExternalStore } from "react";

export function WorkspaceSyncIndicator({ store, foregroundSync }) {
  const progress = useSyncExternalStore(store.subscribe, store.getSnapshot);
  if (!foregroundSync && !progress) return null;

  const count = progress?.showCount && progress.total ? `${progress.current} / ${progress.total}` : null;
  return (
    <span className="sync-indicator" role="status" title={progress?.detail}>
      {count ? `Syncing ${count}` : "Syncing…"}
    </span>
  );
}

export function WorkspaceSyncRetry({ store, error, foregroundSync, onRetry }) {
  const progress = useSyncExternalStore(store.subscribe, store.getSnapshot);
  if (foregroundSync || progress) return null;

  return (
    <button
      className="window-control-button window-control-button--sync-retry"
      type="button"
      title={error}
      aria-label="Sync failed. Retry workspace sync"
      onClick={onRetry}
    >
      Retry sync
    </button>
  );
}
