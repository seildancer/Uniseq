import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { DiaryPinInput } from "./DiaryPinControl.jsx";

export default function DiaryPinReset({ onCancel, onComplete, busy, onBusyChange }) {
  const [lastReset, setLastReset] = useState(null);

  useEffect(() => {
    let mounted = true;
    invoke("diary_pin_last_reset").then(
      (timestamp) => { if (mounted && typeof timestamp === "number") setLastReset(new Date(timestamp * 1000)); },
      () => {},
    );
    return () => { mounted = false; };
  }, []);

  return (
    <div className="diary-pin-reset" onKeyDown={(event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onCancel();
      }
    }}>
      <h3 id="diary-pin-reset-title">Reset diary PIN</h3>
      {lastReset ? (
        <p>Last reset <time dateTime={lastReset.toISOString()}>{lastReset.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</time></p>
      ) : null}
      <p>This replaces the diary PIN on this device.</p>
      <DiaryPinInput reset onConfirm={onComplete} onBusyChange={onBusyChange} />
      <div className="modal-actions">
        <button className="secondary-button" type="button" onClick={onCancel} disabled={busy}>Cancel</button>
      </div>
    </div>
  );
}
