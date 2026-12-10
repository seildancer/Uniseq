import { useLayoutEffect, useRef } from "react";
import { findTouchByIdentifier } from "../utils/touchDrag.js";

const EDGE_WIDTH_PX = 36;
const MOVE_SLOP_PX = 10;
const SWIPE_DISTANCE_PX = 60;
const HORIZONTAL_RATIO = 1.5;
// Give a stationary touch back to the sidebar's 260 ms reorder long press.
const SWIPE_START_TIMEOUT_MS = 250;

function getSwipeAction(target, startX, bounds, sidebarOpen, chatOpen) {
  if (chatOpen) {
    return target.closest(".ai-chat-dock") ? { panel: "chat", open: false, direction: 1 } : null;
  }
  if (sidebarOpen) {
    return target.closest(".workspace-sidebar, .sidebar-mobile-backdrop")
      ? { panel: "sidebar", open: false, direction: -1 }
      : null;
  }
  if (startX - bounds.left <= EDGE_WIDTH_PX) {
    return { panel: "sidebar", open: true, direction: 1 };
  }
  if (bounds.right - startX <= EDGE_WIDTH_PX) {
    return { panel: "chat", open: true, direction: -1 };
  }
  return null;
}

export function useMobilePanelSwipe(bodyRef, { enabled, sidebarOpen, chatOpen, onSwipe }) {
  const onSwipeRef = useRef(onSwipe);
  useLayoutEffect(() => {
    onSwipeRef.current = onSwipe;
  });

  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!enabled || !body) return;

    let swipe = null;

    function cancel() {
      swipe = null;
    }

    function start(event) {
      cancel();
      const target = event.target;
      if (event.touches.length !== 1 || !(target instanceof Element) || !body.contains(target)) return;
      if (target.closest("input, textarea, select, [contenteditable], pre, .ai-table-scroll")) return;
      if (!window.getSelection()?.isCollapsed) return;

      const { identifier, clientX, clientY } = event.touches[0];
      const action = getSwipeAction(target, clientX, body.getBoundingClientRect(), sidebarOpen, chatOpen);
      if (!action) return;
      swipe = { action, identifier, startX: clientX, startY: clientY, startTime: event.timeStamp, claimed: false };
    }

    function move(event) {
      if (!swipe) return;
      const touch = findTouchByIdentifier(event.touches, swipe.identifier);
      if (!touch || event.touches.length !== 1 || !event.cancelable) {
        cancel();
        return;
      }

      if (!swipe.claimed) {
        const dx = touch.clientX - swipe.startX;
        const dy = Math.abs(touch.clientY - swipe.startY);
        if (Math.max(Math.abs(dx), dy) < MOVE_SLOP_PX) return;
        if (
          dx * swipe.action.direction < MOVE_SLOP_PX ||
          Math.abs(dx) < dy * HORIZONTAL_RATIO ||
          event.timeStamp - swipe.startTime >= SWIPE_START_TIMEOUT_MS
        ) {
          cancel();
          return;
        }
        swipe.claimed = true;
      }

      event.preventDefault();
    }

    function end(event) {
      const completed = swipe;
      cancel();
      if (!completed?.claimed || event.touches.length !== 0) return;
      const touch = findTouchByIdentifier(event.changedTouches, completed.identifier);
      if (!touch) return;
      const distance = (touch.clientX - completed.startX) * completed.action.direction;
      const dy = Math.abs(touch.clientY - completed.startY);
      if (distance < SWIPE_DISTANCE_PX || distance < dy * HORIZONTAL_RATIO) return;

      event.preventDefault();
      const { panel, open } = completed.action;
      onSwipeRef.current(panel, open);
    }

    // Observe all starts so a second finger outside the workspace cancels the swipe too.
    window.addEventListener("touchstart", start, { capture: true, passive: true });
    body.addEventListener("touchmove", move, { passive: false });
    body.addEventListener("touchend", end, { passive: false });
    body.addEventListener("touchcancel", cancel);
    return () => {
      window.removeEventListener("touchstart", start, true);
      body.removeEventListener("touchmove", move);
      body.removeEventListener("touchend", end);
      body.removeEventListener("touchcancel", cancel);
    };
  }, [bodyRef, enabled, sidebarOpen, chatOpen]);
}
