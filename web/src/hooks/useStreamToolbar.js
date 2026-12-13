import { useLayoutEffect, useRef } from "react";

// Ignore small reversals from touch jitter and overscroll at the end of the list.
const DIRECTION_SLOP = 8;
const BUTTON_GAP = 8;
const CHEVRON_WIDTH = 12;

export function nextToolbarState({ hidden, anchor }, top, tabsTop) {
  if (top < tabsTop) return { hidden: false, anchor: top };
  const reverse = hidden ? anchor - top : top - anchor;
  if (reverse >= DIRECTION_SLOP) return { hidden: !hidden, anchor: top };
  return { hidden, anchor: hidden ? Math.max(anchor, top) : Math.min(anchor, top) };
}

export function streamTitleFit({ available, offset, isMobile, padWidth, labelEnds, hasTabs }) {
  const aligned = offset === 0 || isMobile;
  return {
    pad: aligned && padWidth + CHEVRON_WIDTH + BUTTON_GAP <= available,
    labels: aligned && !hasTabs && (labelEnds.length === 1 || offset === 0)
      && labelEnds.every((end) => end + BUTTON_GAP <= available),
  };
}

export function useStreamToolbar(streamsRef, [first, second], { isMobile, autoHideToolbar }) {
  const jumping = useRef(false);

  useLayoutEffect(() => {
    const streams = streamsRef.current;
    const scroll = streams.parentElement;
    const pad = scroll.querySelector(".scratchpad");
    if (!pad) return;
    const panel = scroll.closest(".editor-panel");
    const slot = panel.querySelector(".editor-panel-chrome-main");
    const backdrop = scroll.querySelector(".stream-toolbar-backdrop");
    const padTitle = pad.querySelector(".scratchpad-toggle span");
    const header = streams.querySelector(".stream-column-header");
    const tab = header.querySelector(".stream-panel-reveal");
    const labels = [...streams.querySelectorAll(".stream-panel-label span")];
    let tabsTop = 0;
    let inset = 0;
    let padEnd = 0;
    let shiftDistance = 0;
    let tools = { hidden: false, anchor: 0 };

    function endDateJump() {
      jumping.current = false;
    }

    function updateScroll() {
      const top = Math.max(0, Math.min(scroll.scrollTop, scroll.scrollHeight - scroll.clientHeight));
      panel.toggleAttribute("data-past-scratchpad", top >= padEnd);
      if (inset) {
        const progress = Math.max(0, Math.min(1, 1 - (padEnd - top) / shiftDistance));
        header.style.paddingInlineStart = `${Math.round(inset * progress)}px`;
      }
      if (autoHideToolbar) {
        // A calendar jump in either direction lands under the tabs alone.
        tools = jumping.current
          ? { hidden: top >= tabsTop, anchor: top }
          : nextToolbarState(tools, top, tabsTop);
        panel.toggleAttribute("data-tools-hidden", tools.hidden);
      }
    }

    function measure() {
      // The slot already excludes search, navigation, sync, AI and window controls.
      const offset = slot.offsetLeft - scroll.parentElement.offsetLeft;
      const fit = streamTitleFit({
        available: slot.clientWidth,
        offset,
        isMobile,
        padWidth: padTitle.offsetWidth,
        labelEnds: labels.map((label) => (labels.length === 1 ? 0 : label.parentElement.offsetLeft) + label.scrollWidth),
        hasTabs: Boolean(tab?.offsetWidth),
      });

      panel.style.setProperty("--stream-title-inset", `${Math.max(0, offset)}px`);
      panel.toggleAttribute("data-pad-in-toolbar", fit.pad);
      panel.toggleAttribute("data-labels-in-toolbar", fit.labels);
      tabsTop = streams.offsetTop;
      padEnd = Math.max(1, tabsTop - backdrop.offsetHeight);
      // A single mobile heading starts aligned with the card and moves clear of search.
      inset = fit.labels ? Math.max(0, offset) : 0;
      shiftDistance = Math.min(padEnd, header.offsetHeight);
      if (!inset) header.style.removeProperty("padding-inline-start");
      updateScroll();
    }

    measure();
    const observer = new ResizeObserver(measure);
    for (const element of [slot, scroll, pad, padTitle, header, ...labels]) {
      observer.observe(element, { box: "border-box" });
    }
    scroll.addEventListener("scroll", updateScroll, { passive: true });
    const jumpEndEvents = ["scrollend", "pointerdown", "wheel", "keydown"];
    if (autoHideToolbar) {
      for (const event of jumpEndEvents) scroll.addEventListener(event, endDateJump, { passive: true });
    }
    return () => {
      observer.disconnect();
      scroll.removeEventListener("scroll", updateScroll);
      for (const event of jumpEndEvents) scroll.removeEventListener(event, endDateJump);
      endDateJump();
      header.style.removeProperty("padding-inline-start");
      panel.style.removeProperty("--stream-title-inset");
      panel.removeAttribute("data-pad-in-toolbar");
      panel.removeAttribute("data-labels-in-toolbar");
      panel.removeAttribute("data-past-scratchpad");
      panel.removeAttribute("data-tools-hidden");
    };
  }, [streamsRef, first, second, isMobile, autoHideToolbar]);

  return function beginDateJump() {
    if (autoHideToolbar) jumping.current = true;
  };
}
