import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  addDaysToDateName,
  buildCenteredDateRange,
  buildDateRange,
  compareDateNames,
} from "../utils/streamDates.js";

const INITIAL_RENDER_DAYS = 21;
const EXPAND_DAYS = 14;
const SCROLL_THRESHOLD_PX = 480;

export function useLazyStreamDateRange({
  selectedDate,
  earliestDateName = null,
  latestDateName = null,
  scrollContainerRef,
  disabled = false,
}) {
  // Scroll to the selection against its new date range, never the previous list.
  const initialRange = useMemo(
    () => buildCenteredDateRange(selectedDate, INITIAL_RENDER_DAYS, earliestDateName, latestDateName),
    [selectedDate, earliestDateName, latestDateName],
  );
  const [expanded, setExpanded] = useState(null);
  const range = expanded?.initialRange === initialRange ? expanded : initialRange;
  const pendingTopExpansionRef = useRef(null);

  const canExpandOlder = !earliestDateName || compareDateNames(range.startDateName, earliestDateName) > 0;
  const canExpandNewer = !latestDateName || compareDateNames(range.endDateName, latestDateName) < 0;

  useEffect(() => {
    const container = scrollContainerRef.current;
    if (disabled || !container) {
      return undefined;
    }

    function handleScroll() {
      if (container.scrollTop <= SCROLL_THRESHOLD_PX && canExpandNewer) {
        let endDateName = addDaysToDateName(range.endDateName, EXPAND_DAYS);
        if (latestDateName && compareDateNames(endDateName, latestDateName) > 0) {
          endDateName = latestDateName;
        }
        pendingTopExpansionRef.current = container.scrollHeight;
        setExpanded({ initialRange, startDateName: range.startDateName, endDateName });
        return;
      }

      const remainingBottom = container.scrollHeight - container.scrollTop - container.clientHeight;
      if (remainingBottom <= SCROLL_THRESHOLD_PX && canExpandOlder) {
        let startDateName = addDaysToDateName(range.startDateName, -EXPAND_DAYS);
        if (earliestDateName && compareDateNames(startDateName, earliestDateName) < 0) {
          startDateName = earliestDateName;
        }
        setExpanded({ initialRange, startDateName, endDateName: range.endDateName });
      }
    }

    handleScroll();
    container.addEventListener("scroll", handleScroll, { passive: true });
    return () => {
      container.removeEventListener("scroll", handleScroll);
    };
  }, [
    canExpandNewer,
    canExpandOlder,
    disabled,
    earliestDateName,
    latestDateName,
    initialRange,
    range,
    scrollContainerRef,
  ]);

  useLayoutEffect(() => {
    const previousScrollHeight = pendingTopExpansionRef.current;
    if (previousScrollHeight === null) {
      return;
    }

    const container = scrollContainerRef.current;
    pendingTopExpansionRef.current = null;
    if (!container) {
      return;
    }

    const heightDelta = container.scrollHeight - previousScrollHeight;
    if (heightDelta > 0) {
      container.scrollTop += heightDelta;
    }
  }, [range, scrollContainerRef]);

  const visibleDates = useMemo(
    () => buildDateRange(range.endDateName, range.startDateName),
    [range.endDateName, range.startDateName],
  );

  return {
    visibleDates,
  };
}
