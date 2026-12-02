import { useLayoutEffect, useRef } from "react";
import DiaryPinControl from "./DiaryPinControl.jsx";

export default function DiaryPrivacyEditor({ className, privacy, isDiary, requiresUnlock = true, children }) {
  const wrapperRef = useRef(null);
  const { diaryBlurEnabled } = privacy;
  const locked = isDiary && requiresUnlock && diaryBlurEnabled;

  useLayoutEffect(() => {
    if (locked && wrapperRef.current.firstElementChild.contains(document.activeElement)) {
      document.activeElement.blur();
    }
  }, [locked]);

  return (
    <div
      ref={wrapperRef}
      className={`${className}${locked ? ` ${className}--privacy-blurred` : ""}`}
    >
      {isDiary ? (
        <div
          className="diary-editor-content"
          inert={locked ? "" : undefined}
          aria-hidden={locked ? true : undefined}
          onFocusCapture={locked ? (event) => {
            // WebViews without inert can still send keyboard focus into the editor.
            event.stopPropagation();
            event.target.blur();
          } : undefined}
        >
          {children}
        </div>
      ) : children}
      {locked ? (
        <DiaryPinControl
          privacy={privacy}
          variant="entry"
          onUnlock={() => {
            wrapperRef.current?.querySelector(".ProseMirror")?.focus({ preventScroll: true });
          }}
        />
      ) : null}
    </div>
  );
}
