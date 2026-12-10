import { useLayoutEffect, useRef } from "react";
import { findTouchByIdentifier } from "../utils/touchDrag.js";

const PANEL_TRAVEL = 0.24; // Fraction of panel width traveled during the focus transition.
const MOVE_SLOP_PX = 8;
const HORIZONTAL_RATIO = 1.5;
const LONG_PRESS_MS = 250;
const FLING_VELOCITY = 0.5; // CSS pixels per millisecond
const VELOCITY_WINDOW_MS = 100;

function getSwipeAction(direction, sidebarOpen, chatOpen) {
  if (chatOpen) return direction === 1 ? { panel: "chat", open: false } : null;
  if (sidebarOpen) return direction === -1 ? { panel: "sidebar", open: false } : null;
  return direction === 1 ? { panel: "sidebar", open: true } : { panel: "chat", open: true };
}

export function useMobilePanelSwipe(bodyRef, { enabled, sidebarOpen, chatOpen, onSwipe }) {
  const onSwipeRef = useRef(onSwipe);
  useLayoutEffect(() => {
    onSwipeRef.current = onSwipe;
  });

  useLayoutEffect(() => {
    const body = bodyRef.current;
    const layout = body?.closest(".workspace-layout");
    if (!enabled || !layout) return;

    let swipe = null;

    function cancel() {
      if (swipe?.action) {
        cancelAnimationFrame(swipe.frame);
        delete body.dataset.panelSwipe;
        swipe.panel.style.removeProperty("transform");
        swipe.content.style.removeProperty("filter");
        swipe.content.style.removeProperty("opacity");
        swipe.gradient?.style.removeProperty("transform");
        swipe.gradient?.style.removeProperty("opacity");
        swipe.gradientDepth?.style.removeProperty("opacity");
        swipe.backdrop?.style.removeProperty("opacity");
        swipe.editor?.style.removeProperty("scale");
        swipe.editor?.style.removeProperty("filter");
      }
      swipe = null;
    }

    function renderSwipe() {
      swipe.frame = null;
      const dx = swipe.x - swipe.startX - swipe.direction * MOVE_SLOP_PX;
      const progress = Math.max(0, Math.min(1, swipe.startProgress + dx * swipe.openDirection / swipe.width));
      const offset = -swipe.openDirection * (1 - progress) * swipe.width * PANEL_TRAVEL;
      swipe.panel.style.transform = `translate3d(${offset}px, 0, 0)`;
      swipe.content.style.opacity = String(progress * progress * (3 - 2 * progress));
      if (!swipe.reducedMotion) swipe.content.style.filter = progress === 1 ? "none" : `blur(${5 * (1 - progress) ** 2}px)`;
      if (swipe.gradient) {
        // The field starts behind the menu and always reaches the far side of the screen.
        swipe.gradient.style.transform = `scaleX(${1 + Math.abs(offset) / swipe.viewportWidth})`;
        swipe.gradient.style.opacity = String(progress);
        swipe.gradientDepth.style.opacity = String(progress ** 0.7);
      }
      if (swipe.backdrop) swipe.backdrop.style.opacity = String(1 - (1 - progress) ** 3);
      if (swipe.editor) {
        const depth = 1 - (1 - progress) ** 2;
        if (!swipe.reducedMotion) swipe.editor.style.scale = String(1 - 0.05 * depth);
        swipe.editor.style.filter = `blur(${6 * depth}px)`;
      }
    }

    function start(event) {
      cancel();
      const target = event.target;
      if (event.touches.length !== 1 || !(target instanceof Element) || !layout.contains(target)) return;
      if (!body.contains(target) && !target.closest(".workspace-corner-controls")) return;
      if (target.closest("input, textarea, select, pre, .ai-table-scroll, .scratchpad-resizer")) return;
      const editable = target.closest("[contenteditable]:not([contenteditable='false'])");
      if (editable && !editable.closest(".cm-editor[data-editor-idle]")) return;
      if (window.getSelection()?.isCollapsed === false) return;

      const { identifier, clientX, clientY } = event.touches[0];
      swipe = {
        identifier,
        startX: clientX,
        startY: clientY,
        startTime: event.timeStamp,
        // Leave time for native text selection and sidebar reorder long presses.
        canLongPress: Boolean(editable || target.closest("[data-stream-row], [data-page-row], .ai-message-body")),
        samples: [{ x: clientX, time: event.timeStamp }],
      };
    }

    function move(event) {
      if (!swipe) return;
      const touch = findTouchByIdentifier(event.touches, swipe.identifier);
      if (!touch || event.touches.length !== 1 || !event.cancelable) {
        cancel();
        return;
      }

      const dx = touch.clientX - swipe.startX;
      if (!swipe.action) {
        const dy = Math.abs(touch.clientY - swipe.startY);
        if (Math.max(Math.abs(dx), dy) < MOVE_SLOP_PX) return;
        if (
          Math.abs(dx) < dy * HORIZONTAL_RATIO ||
          Math.abs(dx) < MOVE_SLOP_PX ||
          (swipe.canLongPress && event.timeStamp - swipe.startTime >= LONG_PRESS_MS)
        ) {
          cancel();
          return;
        }

        const direction = Math.sign(dx);
        const action = getSwipeAction(direction, sidebarOpen, chatOpen);
        if (!action) {
          cancel();
          return;
        }
        const isSidebar = action.panel === "sidebar";
        const panel = body.querySelector(isSidebar ? ":scope > .workspace-sidebar" : ":scope > .ai-chat-dock");
        const panelBounds = panel?.getBoundingClientRect();
        if (!panelBounds?.width) {
          cancel();
          return;
        }

        const bounds = body.getBoundingClientRect();
        const available = direction === 1 ? bounds.right - swipe.startX : swipe.startX - bounds.left;
        const { width } = panelBounds;
        swipe.action = action;
        swipe.panel = panel;
        swipe.gradient = panel.querySelector(":scope > .mobile-panel-gradient");
        swipe.gradientDepth = swipe.gradient?.firstElementChild;
        swipe.viewportWidth = bounds.width;
        swipe.backdrop = body.querySelector(":scope > .mobile-panel-backdrop");
        swipe.editor = body.querySelector(":scope > .editor-panel");
        swipe.direction = direction;
        swipe.width = width;
        // Pick up from the current rendered position if a transition is still settling.
        swipe.openDirection = isSidebar ? 1 : -1;
        swipe.startProgress = 1 + (panelBounds.left - bounds.left) * swipe.openDirection / (width * PANEL_TRAVEL);
        swipe.content = panel.querySelector(isSidebar ? ".workspace-sidebar-surface" : ".ai-chat-dialog");
        swipe.reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
        swipe.commitDistance = Math.min(96, width * 0.35, Math.max(20, available * 0.6));
        body.dataset.panelSwipe = action.panel;
      }

      event.preventDefault();
      swipe.x = touch.clientX;
      // Coalesce touch events into one update to the moving layers per frame.
      swipe.frame ??= requestAnimationFrame(renderSwipe);

      swipe.samples.push({ x: touch.clientX, time: event.timeStamp });
      while (event.timeStamp - swipe.samples[0].time > VELOCITY_WINDOW_MS) swipe.samples.shift();
    }

    function end(event) {
      const completed = swipe;
      cancel();
      if (!completed?.action || event.touches.length !== 0) return;
      const touch = findTouchByIdentifier(event.changedTouches, completed.identifier);
      if (!touch) return;

      event.preventDefault();
      const distance = (touch.clientX - completed.startX) * completed.direction;
      const recent = completed.samples.find(({ time }) => event.timeStamp - time <= VELOCITY_WINDOW_MS);
      const elapsed = recent && event.timeStamp - recent.time;
      const velocity = elapsed > 0 ? ((touch.clientX - recent.x) * completed.direction) / elapsed : 0;
      const commit = Math.abs(velocity) >= FLING_VELOCITY
        ? velocity > 0 && distance >= MOVE_SLOP_PX * 2
        : distance >= completed.commitDistance;
      if (commit) onSwipeRef.current(completed.action.panel, completed.action.open);
    }

    // A second finger may land outside the workspace, for example on an overlay.
    window.addEventListener("touchstart", start, { capture: true, passive: true });
    layout.addEventListener("touchmove", move, { passive: false });
    layout.addEventListener("touchend", end, { passive: false });
    layout.addEventListener("touchcancel", cancel);
    return () => {
      cancel();
      window.removeEventListener("touchstart", start, true);
      layout.removeEventListener("touchmove", move);
      layout.removeEventListener("touchend", end);
      layout.removeEventListener("touchcancel", cancel);
    };
  }, [bodyRef, enabled, sidebarOpen, chatOpen]);
}
