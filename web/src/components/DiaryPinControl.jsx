import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";

function DiaryLockIcon() {
  return (
    <svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="3.5" y="7" width="9" height="6.5" rx="1.3" />
      <path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" />
    </svg>
  );
}

export function DiaryPinInput({ request, onConfirm, showLock, closing, onClosed, reset = false, onBusyChange }) {
  const inputRef = useRef(null);
  const busyRef = useRef(false);
  const legacyAttemptRef = useRef(null);
  const [phase, setPhase] = useState(reset ? "setup" : null);
  const [value, setValue] = useState("");
  const [firstPin, setFirstPin] = useState("");
  const [previousPassword, setPreviousPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const legacy = phase === "legacy";
  const hint = {
    setup: "Choose a 4-digit PIN",
    repeat: "Repeat your 4-digit PIN",
    migration: "Choose a 4-digit PIN",
  }[phase];

  useLayoutEffect(() => {
    inputRef.current.focus({ preventScroll: true });
  }, []);

  useEffect(() => {
    if (reset) return;
    let active = true;
    invoke("diary_password_mode").then(
      (mode) => { if (active) setPhase(mode); },
      () => { if (active) setError("Could not load the diary PIN."); },
    );
    return () => { active = false; };
  }, [reset]);

  const advancePin = useCallback(async () => {
    if (closing || busyRef.current || !phase || legacy || value.length !== 4) return;
    setValue("");
    if (phase === "setup") {
      setFirstPin(value);
      setPhase("repeat");
      return;
    }
    if (phase === "repeat" && firstPin !== value) {
      setError("PINs didn’t match");
      setFirstPin("");
      setPhase("setup");
      return;
    }

    busyRef.current = true;
    setBusy(true);
    onBusyChange?.(true);
    try {
      const result = reset
        ? await invoke("reset_diary_pin", { password: value, confirmation: firstPin })
        : await invoke("confirm_diary_password", {
          password: value,
          confirmation: phase === "repeat" ? firstPin : null,
          previousPassword: previousPassword || null,
        });
      if (result === "unlocked" || result === true) {
        onConfirm(request);
      } else if (reset) {
        setError("Could not reset the diary PIN. Try again.");
      } else if (previousPassword) {
        setPreviousPassword("");
        setFirstPin("");
        setPhase("legacy");
        setError("Incorrect password");
      } else {
        setError(phase === "pin" ? "Incorrect PIN" : "Reopen to try again");
      }
    } catch {
      setError(reset ? "Could not reset the diary PIN. Try again." : "Could not check the diary PIN. Try again.");
    } finally {
      busyRef.current = false;
      setBusy(false);
      onBusyChange?.(false);
    }
  }, [closing, firstPin, legacy, onBusyChange, onConfirm, phase, previousPassword, request, reset, value]);

  useEffect(() => {
    void advancePin();
  }, [advancePin]);

  const checkLegacy = useCallback(async (password) => {
    if (closing || !password || legacyAttemptRef.current?.password === password) return;
    const attempt = { password };
    legacyAttemptRef.current = attempt;
    setBusy(true);
    setError("");
    try {
      const result = await invoke("confirm_diary_password", {
        password,
        confirmation: null,
        previousPassword: null,
      });
      if (!inputRef.current || legacyAttemptRef.current !== attempt) return;
      if (result === "unlocked") {
        onConfirm(request);
      } else if (result === "choose_pin") {
        setPreviousPassword(password);
        setValue("");
        setPhase("migration");
      } else {
        setError("Incorrect password");
      }
    } catch {
      if (legacyAttemptRef.current === attempt) setError("Could not check the diary password.");
    } finally {
      if (legacyAttemptRef.current === attempt) setBusy(false);
    }
  }, [closing, onConfirm, request]);

  useEffect(() => {
    if (legacy && /^[0-9]{4}$/.test(value)) void checkLegacy(value);
  }, [checkLegacy, legacy, value]);

  function submit(event) {
    event.preventDefault();
    if (legacy && !busy) {
      legacyAttemptRef.current = null;
      void checkLegacy(value);
    }
  }

  const statusId = useId();
  const status = error || (busy ? "" : hint);
  return (
    <form
      className={`diary-pin-form${closing ? " diary-pin-form--closing" : ""}`}
      onSubmit={submit}
      onAnimationEnd={closing ? onClosed : undefined}
      onTransitionEnd={(event) => {
        if (closing && event.target === event.currentTarget && event.propertyName === "opacity") onClosed();
      }}
      aria-busy={busy}
      inert={closing ? "" : undefined}
      aria-hidden={closing ? true : undefined}
      data-invalid={error ? "" : undefined}
    >
      {showLock ? <span className="diary-pin-form-lock"><DiaryLockIcon /></span> : null}
      <div className={`diary-pin-field${legacy ? " diary-pin-field--legacy" : ""}`}>
        {!legacy ? (
          <div className="diary-pin-slots" aria-hidden="true">
            {[0, 1, 2, 3].map((index) => (
              <span
                key={index}
                data-filled={busy || index < value.length ? "" : undefined}
                data-next={!busy && index === value.length ? "" : undefined}
              />
            ))}
          </div>
        ) : null}
        <input
          ref={inputRef}
          type="password"
          aria-label={legacy ? "Current diary password" : hint || "4-digit diary PIN"}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? statusId : undefined}
          inputMode={legacy ? "text" : "numeric"}
          enterKeyHint="done"
          autoComplete="off"
          maxLength={legacy ? undefined : 4}
          value={closing ? "" : value}
          disabled={closing}
          onChange={(event) => {
            if (busyRef.current) return;
            if (legacy && legacyAttemptRef.current) {
              legacyAttemptRef.current = null;
              setBusy(false);
            }
            setError("");
            const input = event.target.value;
            setValue(legacy ? input : input.replace(/[^0-9]/g, "").slice(0, 4));
          }}
        />
      </div>
      {status ? (
        <div className="diary-pin-status" id={statusId} role={error ? "alert" : undefined}>{status}</div>
      ) : null}
    </form>
  );
}

export default function DiaryPinControl({ privacy, variant, onUnlock }) {
  const anchor = useId();
  const controlRef = useRef(null);
  const triggerRef = useRef(null);
  const dismissHoverRef = useRef(false);
  const { request, requestUnlock, confirmUnlock, cancelUnlock } = privacy;
  const active = request?.anchor === anchor ? request : null;
  const [lastOpen, setLastOpen] = useState(null);
  const displayed = active ?? lastOpen;
  const sidebar = variant === "sidebar";

  useLayoutEffect(() => {
    if (active) {
      setLastOpen(active);
    } else if (lastOpen) {
      if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
        setLastOpen(null);
        return;
      }
      // Also remove the form if the browser interrupts the exit animation.
      const fallback = window.setTimeout(() => setLastOpen(null), 180);
      return () => window.clearTimeout(fallback);
    }
  }, [active, lastOpen]);

  useEffect(() => {
    if (!active) return;
    function dismissOutside(event) {
      if (!controlRef.current?.contains(event.target)) cancelUnlock(active);
    }
    document.addEventListener("pointerdown", dismissOutside, true);
    return () => {
      document.removeEventListener("pointerdown", dismissOutside, true);
      cancelUnlock(active);
    };
  }, [active, cancelUnlock]);

  function open(openedByHover = false) {
    if (active) {
      controlRef.current.querySelector("input")?.focus({ preventScroll: true });
      return;
    }
    requestUnlock(anchor, onUnlock, openedByHover);
  }

  return (
    <div
      ref={controlRef}
      className={`diary-pin-control diary-pin-control--${variant}${active ? " diary-pin-control--open" : displayed ? " diary-pin-control--closing" : ""}`}
      onPointerMove={(event) => {
        if (event.pointerType === "mouse" && !active && !dismissHoverRef.current) {
          flushSync(() => open(true));
        }
      }}
      onPointerLeave={(event) => {
        dismissHoverRef.current = false;
        if (event.pointerType === "mouse" && active?.openedByHover) cancelUnlock(active);
      }}
      onBlur={(event) => {
        if (active && !event.currentTarget.contains(event.relatedTarget)) cancelUnlock(active);
      }}
      onKeyDownCapture={(event) => {
        if (active && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          dismissHoverRef.current = true;
          triggerRef.current.focus({ preventScroll: true });
          cancelUnlock(active);
        }
      }}
    >
      <button
        ref={triggerRef}
        className={sidebar ? "stream-blur-toggle" : "diary-editor-unlock"}
        type="button"
        aria-label={sidebar ? "Unlock all diary entries" : "Unlock diary"}
        aria-expanded={Boolean(active)}
        onClick={() => flushSync(open)}
      >
        {sidebar || !displayed ? <DiaryLockIcon /> : null}
      </button>
      {displayed ? (
        <DiaryPinInput
          key={displayed.id}
          request={displayed}
          onConfirm={confirmUnlock}
          showLock={!sidebar}
          closing={!active}
          onClosed={() => setLastOpen(null)}
        />
      ) : null}
    </div>
  );
}
