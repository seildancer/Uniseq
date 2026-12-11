import { useState, useEffect } from "react";

const MOBILE_QUERY = "(max-width: 820px), (pointer: coarse)";
const MIN_KEYBOARD_HEIGHT = 50;

function getKeyboardHeight() {
  const vv = window.visualViewport;
  if (!vv) return 0;
  return Math.max(0, Math.round(window.innerHeight - vv.offsetTop - vv.height));
}

function getVisibleViewportHeight() {
  const vv = window.visualViewport;
  if (!vv) return window.innerHeight;
  return Math.max(0, Math.round(vv.height + vv.offsetTop));
}

function isEditable(el) {
  if (!el) return false;
  const tag = el.tagName?.toLowerCase();
  return tag === "input" || tag === "textarea" || el.isContentEditable;
}

export function observeMobileKeyboard(onChange) {
  let rafId = null;
  let timer = null;
  let previous;

  function update() {
    cancelAnimationFrame(rafId);
    rafId = requestAnimationFrame(() => {
      const keyboardHeight = getKeyboardHeight();
      // Keep editing focus after IME dismissal so Android still offers Cut
      // in the native selection menu.
      const snapshot = {
        keyboardHeight,
        visibleViewportHeight: getVisibleViewportHeight(),
        isKeyboardVisible: keyboardHeight > MIN_KEYBOARD_HEIGHT && isEditable(document.activeElement),
      };
      if (previous?.keyboardHeight === snapshot.keyboardHeight
        && previous.visibleViewportHeight === snapshot.visibleViewportHeight
        && previous.isKeyboardVisible === snapshot.isKeyboardVisible) return;
      previous = snapshot;
      onChange(snapshot);
    });
  }

  function debounced() {
    clearTimeout(timer);
    timer = setTimeout(update, 60);
  }

  update();
  window.addEventListener("resize", debounced);
  const vv = window.visualViewport;
  vv?.addEventListener("resize", debounced);
  vv?.addEventListener("scroll", debounced);
  document.addEventListener("focusin", debounced);
  document.addEventListener("focusout", debounced);

  return () => {
    clearTimeout(timer);
    cancelAnimationFrame(rafId);
    window.removeEventListener("resize", debounced);
    vv?.removeEventListener("resize", debounced);
    vv?.removeEventListener("scroll", debounced);
    document.removeEventListener("focusin", debounced);
    document.removeEventListener("focusout", debounced);
  };
}

export function useMobileKeyboard() {
  const [isMobile, setIsMobile] = useState(
    () => window.matchMedia(MOBILE_QUERY).matches
  );
  const [viewport, setViewport] = useState(() => ({
    keyboardHeight: 0,
    visibleViewportHeight: getVisibleViewportHeight(),
    isKeyboardVisible: false,
  }));

  useEffect(() => {
    const mq = window.matchMedia(MOBILE_QUERY);
    const onMqChange = (e) => setIsMobile(e.matches);
    mq.addEventListener("change", onMqChange);
    return () => mq.removeEventListener("change", onMqChange);
  }, []);

  useEffect(() => {
    if (!isMobile) return;
    return observeMobileKeyboard(setViewport);
  }, [isMobile]);

  return { ...viewport, isMobile, isKeyboardVisible: isMobile && viewport.isKeyboardVisible };
}

export function useMobileKeyboardForced() {
  const real = useMobileKeyboard();
  return { ...real, isMobile: true };
}
