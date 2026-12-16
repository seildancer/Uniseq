import { useEffect, useState, useSyncExternalStore } from "react";

export function SyncProgressOverlay({ store, openingRemote }) {
  const progress = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const total = progress?.total ?? 0;
  const current = Math.min(progress?.current ?? 0, total);
  const determinate = total > 0;
  const percent = determinate
    ? Math.max(current > 0 ? 4 : 0, Math.round((current / total) * 100))
    : null;

  return (
    <div className="progress-overlay" role="status" aria-live="polite" aria-busy="true">
      <div className="progress-card">
        <div className="progress-card-copy">
          <strong>{openingRemote ? "Opening remote workspace" : "Syncing workspace"}</strong>
          <span>{progress?.detail ?? (openingRemote ? "Preparing remote workspace" : "Preparing workspace sync")}</span>
        </div>
        <div className={`progress-bar${determinate ? "" : " progress-bar--indeterminate"}`} aria-hidden="true">
          <div className="progress-bar-fill" style={determinate ? { width: `${percent}%` } : undefined} />
        </div>
        <div className="progress-meta">
          <span>{determinate ? `${current} / ${total}` : "Preparing..."}</span>
          {progress?.phase && <span>{progress.phase.replaceAll("_", " ")}</span>}
        </div>
        {progress?.path && (
          <div className="progress-path" title={progress.path}>
            {progress.path}
          </div>
        )}
      </div>
    </div>
  );
}

export function WorkspaceSyncIndicator({ store, foregroundSync }) {
  const progress = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const count = progress?.showCount && progress.total ? `${progress.current} / ${progress.total}` : null;
  const [lastCount, setLastCount] = useState(count);

  // Progress can clear before the startup sync flag. Preserve the count through fade-out.
  useEffect(() => {
    if (progress) setLastCount(count);
  }, [progress, count]);

  const displayedCount = progress ? count : lastCount;
  return (
    <span className="sync-indicator" role="status" aria-hidden={!foregroundSync && !progress} title={progress?.detail}>
      {displayedCount ? `Syncing ${displayedCount}` : "Syncing…"}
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
