import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { NoteNavigationContext } from "../WorkspaceContext.js";
import StreamSingleEditor from "./StreamSingleEditor";
import DiaryPrivacyEditor from "./DiaryPrivacyEditor.jsx";
import { useLazyStreamDateRange } from "../hooks/useLazyStreamDateRange.js";
import { compareDateNames, formatDateLabel, maxDateName, todayDateName } from "../utils/streamDates.js";
import {
  dateHasAnyStreamContent,
  isDiaryStream,
  streamPageExists,
  streamPageId,
} from "../utils/streamWorkspace.js";

function StreamPanelRail({ label, streamNames, children }) {
  const railRef = useRef(null);

  useLayoutEffect(() => {
    const rail = railRef.current;
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        entry.target.toggleAttribute("data-preview", entry.intersectionRatio < 0.5);
      }
    }, { root: rail, threshold: 0.5 });
    for (const panel of rail.children) observer.observe(panel);
    return () => observer.disconnect();
  }, [streamNames]);

  return (
    <div ref={railRef} className="stream-dual-pane" role="group" aria-label={label}>
      {children}
    </div>
  );
}

export default function StreamView({
  isMobile = false,
  selectedDate,
  streamNames,
  streamPagesByDate,
  pages,
  reloads,
  scrollContainerRef,
  onNavigate,
  onError,
  onRefresh,
  diaryPrivacy,
  hideEmptyDates = false,
}) {
  const isDual = streamNames.length > 1;
  const sourceTarget = useContext(NoteNavigationContext)?.target;
  const { diaryBlurEnabled } = diaryPrivacy;
  const [focusedEditor, setFocusedEditor] = useState(null);
  const [editorReadyByKey, setEditorReadyByKey] = useState(() => new Map());
  const dayRefs = useRef(new Map());
  const editorFocusRefs = useRef(new Map());
  const nonEmptyDateNames = useMemo(() => (
    Array.from(streamPagesByDate.keys())
      .filter((dateName) => dateHasAnyStreamContent(streamPagesByDate, dateName, streamNames))
      .sort((leftDateName, rightDateName) => leftDateName.localeCompare(rightDateName))
  ), [streamNames, streamPagesByDate]);
  const earliestVisibleDateName = useMemo(() => {
    if (!hideEmptyDates) {
      return null;
    }

    const earliestNonEmptyDateName = nonEmptyDateNames[0] ?? null;
    if (!earliestNonEmptyDateName) {
      return selectedDate;
    }
    if (!selectedDate) {
      return earliestNonEmptyDateName;
    }
    return compareDateNames(selectedDate, earliestNonEmptyDateName) < 0
      ? selectedDate
      : earliestNonEmptyDateName;
  }, [hideEmptyDates, nonEmptyDateNames, selectedDate]);
  const latestVisibleDateName = useMemo(() => {
    if (!hideEmptyDates) {
      return maxDateName([todayDateName(), selectedDate, ...streamPagesByDate.keys()], selectedDate);
    }

    const latestNonEmptyDateName = nonEmptyDateNames[nonEmptyDateNames.length - 1] ?? null;
    if (!latestNonEmptyDateName) {
      return selectedDate;
    }
    if (!selectedDate) {
      return latestNonEmptyDateName;
    }
    return compareDateNames(selectedDate, latestNonEmptyDateName) > 0
      ? selectedDate
      : latestNonEmptyDateName;
  }, [hideEmptyDates, nonEmptyDateNames, selectedDate, streamPagesByDate]);
  const latestDateName = useMemo(
    () => latestVisibleDateName,
    [latestVisibleDateName],
  );
  const { visibleDates: lazyVisibleDates } = useLazyStreamDateRange({
    selectedDate,
    earliestDateName: earliestVisibleDateName,
    latestDateName,
    scrollContainerRef,
    disabled: Boolean(focusedEditor),
  });
  const visibleDates = useMemo(
    () => (
      hideEmptyDates
        ? lazyVisibleDates.filter((dateName) => (
          dateName === selectedDate
          || dateHasAnyStreamContent(streamPagesByDate, dateName, streamNames)
        ))
        : lazyVisibleDates
    ),
    [hideEmptyDates, lazyVisibleDates, selectedDate, streamNames, streamPagesByDate],
  );
  const pendingSelectedScrollRef = useRef(selectedDate);
  const selectedScrollStartedRef = useRef(false);
  const selectedScrollGenerationRef = useRef(0);
  const selectedScrollRafRef = useRef(null);

  function cancelSelectedScrollFrame() {
    if (selectedScrollRafRef.current !== null) {
      cancelAnimationFrame(selectedScrollRafRef.current);
      selectedScrollRafRef.current = null;
    }
  }

  function isDateReady(dateName) {
    return streamNames.every((streamName) => {
      const editorKey = `${streamName}/${dateName}`;
      const existingPageId = streamPageExists(streamPagesByDate, dateName, streamName)
        ? streamPageId(streamName, dateName)
        : null;
      if (!existingPageId) {
        return true;
      }

      const readyState = editorReadyByKey.get(editorKey);
      return readyState?.generation === selectedScrollGenerationRef.current && readyState.ready;
    });
  }

  function areDatesReadyThrough(dateName) {
    const targetIndex = visibleDates.indexOf(dateName);
    if (targetIndex < 0) {
      return false;
    }

    for (let index = 0; index <= targetIndex; index += 1) {
      if (!isDateReady(visibleDates[index])) {
        return false;
      }
    }
    return true;
  }

  function scrollDateIntoView(dateName, behavior) {
    const node = dayRefs.current.get(dateName);
    if (!node) {
      return;
    }

    const container = scrollContainerRef.current;
    if (!container) {
      node.scrollIntoView({ block: "start", behavior });
      return;
    }

    const containerRect = container.getBoundingClientRect();
    const nodeRect = node.getBoundingClientRect();
    container.scrollTo({
      top: dateName === visibleDates[0] ? 0 : container.scrollTop + nodeRect.top - containerRect.top,
      behavior,
    });
  }

  function queueFinalSelectedScroll(dateName, generation) {
    cancelSelectedScrollFrame();
    selectedScrollRafRef.current = requestAnimationFrame(() => {
      selectedScrollRafRef.current = null;
      if (selectedScrollGenerationRef.current !== generation) {
        return;
      }
      scrollDateIntoView(dateName, "auto");
    });
  }

  useLayoutEffect(() => {
    selectedScrollGenerationRef.current += 1;
    pendingSelectedScrollRef.current = selectedDate;
    selectedScrollStartedRef.current = false;
    cancelSelectedScrollFrame();

    const container = scrollContainerRef.current;
    if (container) {
      container.scrollTo({ top: container.scrollTop, behavior: "auto" });
    }
  }, [selectedDate, scrollContainerRef]);

  useEffect(() => () => {
    cancelSelectedScrollFrame();
  }, []);

  useEffect(() => {
    if (focusedEditor && !visibleDates.includes(focusedEditor.dateName)) {
      setFocusedEditor(null);
    }
  }, [focusedEditor, visibleDates]);

  useEffect(() => {
    if (focusedEditor && !streamNames.includes(focusedEditor.streamName)) {
      setFocusedEditor(null);
    }
  }, [streamNames, focusedEditor]);

  useLayoutEffect(() => {
    if (!diaryBlurEnabled) {
      setFocusedEditor((current) => current?.startedLockedDraft
        ? { ...current, startedLockedDraft: false }
        : current);
    }
  }, [diaryBlurEnabled]);

  useLayoutEffect(() => {
    if (focusedEditor) {
      return;
    }
    // The editor scrolls directly to the cited block once mounted.
    if (sourceTarget?.source_page_id === streamPageId(streamNames[0], selectedDate)) {
      pendingSelectedScrollRef.current = null;
      cancelSelectedScrollFrame();
      return;
    }
    const dateName = pendingSelectedScrollRef.current;
    if (!dateName || !visibleDates.includes(dateName)) {
      return;
    }
    const didStartScroll = selectedScrollStartedRef.current;
    const datesReady = areDatesReadyThrough(dateName);
    const generation = selectedScrollGenerationRef.current;

    scrollDateIntoView(dateName, didStartScroll ? "auto" : "smooth");
    selectedScrollStartedRef.current = true;

    if (datesReady) {
      pendingSelectedScrollRef.current = null;
      selectedScrollStartedRef.current = false;
      if (didStartScroll) {
        queueFinalSelectedScroll(dateName, generation);
      }
    }
  }, [focusedEditor, selectedDate, visibleDates, editorReadyByKey, streamNames, streamPagesByDate, sourceTarget]);

  function editorFocusRefForKey(editorKey) {
    let focusRef = editorFocusRefs.current.get(editorKey);
    if (!focusRef) {
      focusRef = { current: null };
      editorFocusRefs.current.set(editorKey, focusRef);
    }
    return focusRef;
  }

  function focusPaneEditor(event, editorKey) {
    if (event.currentTarget.querySelector(".diary-editor-unlock")) {
      return;
    }
    if (isMobile && event.pointerType && event.pointerType !== "mouse") {
      return;
    }
    if (event.target.closest?.(".cm-content")) {
      return;
    }
    if (event.button !== undefined && event.button !== 0) {
      return;
    }

    const didFocus = editorFocusRefs.current.get(editorKey)?.current?.({ atEnd: true });
    if (!didFocus) {
      event.currentTarget.querySelector(".cm-content")?.focus();
    }
    if (event.pointerType === "mouse") {
      event.preventDefault();
    }
  }

  function revealStreamPanel(event) {
    const panel = event.currentTarget.closest(".stream-dual-panel");
    const rail = panel.parentElement;
    const left = rail.scrollLeft + panel.getBoundingClientRect().left - rail.getBoundingClientRect().left;
    rail.scrollTo({
      left,
      behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
    });
  }

  function handleEditorFocusChange(focused, dateName, streamName, existingPageId) {
    setFocusedEditor((current) => {
      const sameEditor = current?.dateName === dateName && current?.streamName === streamName;
      if (!focused) return sameEditor ? null : current;
      if (sameEditor) return current;
      return {
        dateName,
        streamName,
        startedLockedDraft: diaryBlurEnabled && isDiaryStream(streamName) && !existingPageId,
      };
    });
  }

  function handleEditorReadyChange(editorKey, ready) {
    setEditorReadyByKey((current) => {
      const nextReadyState = {
        generation: selectedScrollGenerationRef.current,
        ready,
      };
      const currentReadyState = current.get(editorKey);
      if (
        currentReadyState?.generation === nextReadyState.generation
        && currentReadyState?.ready === nextReadyState.ready
      ) {
        return current;
      }

      const next = new Map(current);
      next.set(editorKey, nextReadyState);
      return next;
    });
  }

  return (
    <div className={`stream-dual-wrap${isMobile ? " stream-dual-wrap--mobile" : ""}`}>
      <div className={`stream-day-list${focusedEditor ? " stream-day-list--has-focus" : ""}`}>
        {visibleDates.map((dateName) => {
          const focusedStreamName = focusedEditor?.dateName === dateName ? focusedEditor.streamName : null;
          const isSelected = selectedDate === dateName;
          const paneStates = streamNames.map((streamName) => {
            const editorKey = `${streamName}/${dateName}`;
            const existingPageId = streamPageExists(streamPagesByDate, dateName, streamName)
              ? streamPageId(streamName, dateName)
              : null;
            const focusEditorRef = editorFocusRefForKey(editorKey);
            const readyState = editorReadyByKey.get(editorKey);
            const isReady = !existingPageId
              || (readyState?.generation === selectedScrollGenerationRef.current && readyState.ready);
            // Autosave can turn an empty diary into a saved page before the user finishes writing.
            const isWritingDraft = focusedStreamName === streamName && focusedEditor?.startedLockedDraft;
            return {
              streamName,
              editorKey,
              focusEditorRef,
              existingPageId,
              isReady,
              requiresUnlock: Boolean(existingPageId) && !isWritingDraft,
            };
          });
          const isEmpty = paneStates.every((pane) => !pane.existingPageId);
          const isReady = paneStates.every((pane) => pane.isReady);

          return (
            <section
              key={dateName}
              ref={(node) => {
                if (node) {
                  dayRefs.current.set(dateName, node);
                } else {
                  dayRefs.current.delete(dateName);
                }
              }}
              className={`stream-day-entry${focusedStreamName ? " stream-day-entry--focused" : ""}${isSelected ? " stream-day-entry--selected" : ""}${isEmpty ? " stream-day-entry--empty" : ""}${isReady ? " stream-day-entry--ready" : " stream-day-entry--loading"}`}
            >
              <div className="stream-day-entry-header">
                <h2 className="stream-day-entry-title">{formatDateLabel(dateName)}</h2>
              </div>

              <div className="stream-day-entry-body">
                {isDual ? (
                  <StreamPanelRail label={formatDateLabel(dateName)} streamNames={streamNames}>
                    {paneStates.map(({ streamName, editorKey, focusEditorRef, existingPageId, requiresUnlock }) => (
                      <div
                        key={editorKey}
                        className="stream-dual-panel"
                        onPointerDown={(event) => focusPaneEditor(event, editorKey)}
                      >
                        <p className="stream-panel-label">
                          <span className="stream-panel-label-text">{streamName}</span>
                          <button
                            type="button"
                            className="stream-panel-reveal"
                            onPointerDown={(event) => event.stopPropagation()}
                            onClick={revealStreamPanel}
                          >
                            {streamName}
                          </button>
                        </p>
                        <DiaryPrivacyEditor
                          className="stream-editor-pane"
                          privacy={diaryPrivacy}
                          isDiary={isDiaryStream(streamName)}
                          requiresUnlock={requiresUnlock}
                        >
                          <StreamSingleEditor
                            key={editorKey}
                            streamName={streamName}
                            dateName={dateName}
                            existingPageId={existingPageId}
                            pages={pages}
                            reloadToken={`${reloads.all}:${reloads.byPage.get(existingPageId) ?? 0}`}
                            onNavigate={onNavigate}
                            onError={onError}
                            onRefresh={onRefresh}
                            focusEditorRef={focusEditorRef}
                            onReadyChange={(ready) => handleEditorReadyChange(editorKey, ready)}
                            onFocusChange={(focused) => handleEditorFocusChange(focused, dateName, streamName, existingPageId)}
                          />
                        </DiaryPrivacyEditor>
                      </div>
                    ))}
                  </StreamPanelRail>
                ) : (
                  paneStates.map(({ streamName, editorKey, focusEditorRef, existingPageId, requiresUnlock }) => (
                    <div
                      key={editorKey}
                      className="stream-single-pane"
                      onPointerDown={(event) => focusPaneEditor(event, editorKey)}
                    >
                      <p className="stream-panel-label">{streamName}</p>
                      <DiaryPrivacyEditor
                        className="stream-editor-pane"
                        privacy={diaryPrivacy}
                        isDiary={isDiaryStream(streamName)}
                        requiresUnlock={requiresUnlock}
                      >
                        <StreamSingleEditor
                          key={editorKey}
                          streamName={streamName}
                          dateName={dateName}
                          existingPageId={existingPageId}
                          pages={pages}
                          reloadToken={`${reloads.all}:${reloads.byPage.get(existingPageId) ?? 0}`}
                          onNavigate={onNavigate}
                          onError={onError}
                          onRefresh={onRefresh}
                          focusEditorRef={focusEditorRef}
                          onReadyChange={(ready) => handleEditorReadyChange(editorKey, ready)}
                          onFocusChange={(focused) => handleEditorFocusChange(focused, dateName, streamName, existingPageId)}
                        />
                      </DiaryPrivacyEditor>
                    </div>
                  ))
                )}
              </div>
            </section>
          );
        })}
      </div>
    </div>
  );
}
