import { useCallback, useLayoutEffect, useRef, useState } from "react";

export function useDiaryPrivacy(workspace) {
  const [diaryBlurEnabled, setDiaryBlurEnabled] = useState(true);
  const [request, setRequest] = useState(null);
  const requestRef = useRef(null);
  const requestId = useRef(0);

  useLayoutEffect(() => {
    requestRef.current = null;
    setRequest(null);
    setDiaryBlurEnabled(true);
  }, [workspace]);

  const cancelUnlock = useCallback((pending) => {
    if (requestRef.current !== pending) return;
    requestRef.current = null;
    setRequest(null);
  }, []);

  const requestUnlock = useCallback((anchor, onUnlock, openedByHover) => {
    if (requestRef.current?.anchor === anchor) return;
    const pending = { id: ++requestId.current, anchor, onUnlock, openedByHover };
    requestRef.current = pending;
    setRequest(pending);
  }, []);

  function confirmUnlock(pending) {
    if (requestRef.current !== pending) return;
    cancelUnlock(pending);
    setDiaryBlurEnabled(false);
    // Focus after the editor becomes interactive.
    if (pending.onUnlock) requestAnimationFrame(pending.onUnlock);
  }

  function lockDiary() {
    if (requestRef.current) cancelUnlock(requestRef.current);
    setDiaryBlurEnabled(true);
  }

  return {
    diaryBlurEnabled, request, requestUnlock, confirmUnlock, cancelUnlock, lockDiary,
  };
}
