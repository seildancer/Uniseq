export function resolveAiChatPresentation(isMobile) {
  return isMobile ? "mobile" : "desktop";
}

export const DEFAULT_AI_CHAT_MODEL = "gpt-6-luna";

export const FALLBACK_AI_CHAT_MODELS = [DEFAULT_AI_CHAT_MODEL, "gpt-6.1-sol"];

export function normalizeAiChatModel(model) {
  return (typeof model === "string" && model.trim()) || DEFAULT_AI_CHAT_MODEL;
}

export function resolveAiChatModel(preferred, models) {
  if (models.includes(preferred)) return preferred;
  const family = preferred.slice(preferred.lastIndexOf("-"));
  return models.find((model) => model.endsWith(family)) ?? models[0] ?? "";
}

export function createClosedAiChatState(
  apiKey = "",
  model = DEFAULT_AI_CHAT_MODEL,
) {
  return {
    isOpen: false,
    loadingSession: false,
    sending: false,
    stopping: false,
    requestId: "",
    requestReady: false,
    retryMessage: "",
    retryFromIndex: null,
    responseStatus: "",
    presentation: "desktop",
    sessionId: "",
    sessionTitle: "",
    isPrivate: false,
    sessions: [],
    previewSummary: "",
    truncated: false,
    messages: [],
    draft: "",
    apiKey,
    model: normalizeAiChatModel(model),
    error: "",
  };
}

export function createOpeningAiChatState(
  isMobile,
  apiKey = "",
  model = DEFAULT_AI_CHAT_MODEL,
) {
  return {
    ...createClosedAiChatState(apiKey, model),
    isOpen: true,
    loadingSession: true,
    presentation: resolveAiChatPresentation(isMobile),
  };
}

export function applyOpenedAiChatSession(
  openedSession,
  isMobile,
  apiKey = "",
  model = DEFAULT_AI_CHAT_MODEL,
) {
  return {
    ...createOpeningAiChatState(isMobile, apiKey, model),
    loadingSession: false,
    sessionId: openedSession?.session_id ?? "",
    sessionTitle: openedSession?.title ?? "New chat",
    isPrivate: Boolean(openedSession?.is_private),
    previewSummary: openedSession?.preview_summary ?? "",
    truncated: Boolean(openedSession?.truncated),
    messages: Array.isArray(openedSession?.messages)
      ? openedSession.messages
      : [],
  };
}

export function applyLoadedAiChatSession(
  session,
  currentState,
  isMobile,
  apiKey = "",
  model = DEFAULT_AI_CHAT_MODEL,
) {
  return {
    ...currentState,
    isOpen: true,
    loadingSession: false,
    sending: false,
    stopping: false,
    requestReady: false,
    requestId: "",
    retryMessage: "",
    retryFromIndex: null,
    responseStatus: "",
    presentation: resolveAiChatPresentation(isMobile),
    sessionId: session?.session_id ?? "",
    sessionTitle: session?.title ?? "New chat",
    isPrivate: Boolean(session?.is_private),
    previewSummary: session?.preview_summary ?? "",
    truncated: Boolean(session?.truncated),
    messages: Array.isArray(session?.messages) ? session.messages : [],
    draft: "",
    apiKey,
    model: normalizeAiChatModel(model),
    error: "",
  };
}

export function appendAiChatMessage(state, role, content) {
  return {
    ...state,
    messages: [...(state?.messages ?? []), { role, content }],
  };
}

export function reopenAiChatState(state, isMobile) {
  return {
    ...state,
    isOpen: true,
    loadingSession: false,
    presentation: resolveAiChatPresentation(isMobile),
  };
}

export function beginAiChatResponse(state, content, requestId, retry = false) {
  const messages =
    retry && state.retryFromIndex != null
      ? state.messages.slice(0, state.retryFromIndex)
      : state.messages;
  return {
    ...state,
    messages: [
      ...messages,
      { role: "user", content },
      { role: "assistant", content: "" },
    ],
    draft: retry ? state.draft : "",
    sending: true,
    requestReady: false,
    stopping: false,
    requestId,
    retryMessage: content,
    retryFromIndex: messages.length,
    responseStatus: "",
    error: "",
  };
}

export function appendAiChatDelta(state, requestId, delta) {
  if (!state.sending || state.requestId !== requestId) return state;
  if (!delta) return { ...state, requestReady: true };
  const index = state.messages.length - 1;
  if (state.messages[index]?.role !== "assistant") return state;
  return {
    ...state,
    requestReady: true,
    messages: state.messages.map((message, i) =>
      i === index ? { ...message, content: message.content + delta } : message,
    ),
  };
}

export function shouldShowAiChatPreview(state) {
  return Boolean(state?.previewSummary);
}

// Keep editor text in the workspace. Only pass identity, revision and a byte
// position to the local search command. Dual streams need an explicit cursor.
export function aiChatView(selection, editor, today) {
  let pageId = selection.kind === "page" ? selection.pageId
    : selection.kind === "stream_single" ? `stream:${selection.streamName}/${selection.dateName}` : null;
  if (editor?.pageId?.startsWith("stream:") && selection.kind !== "page") {
    pageId = editor.pageId;
  }
  if (!pageId || /^stream:diary\//i.test(pageId)) return { today };
  if (editor?.pageId !== pageId) return { today, page_id: pageId };
  const cursor = editor.read();
  return cursor ? { today, page_id: pageId, ...cursor } : { today };
}

export function editorByteOffset(text, position) {
  // CodeMirror counts UTF-16 code units, treating CRLF as one newline.
  let index = 0;
  for (let i = 0; i < position && index < text.length; i++) {
    index += text.startsWith("\r\n", index) ? 2 : 1;
  }
  return new TextEncoder().encode(text.slice(0, index)).length;
}

export function sourceSelection(text, revision, handle) {
  const expected = handle.source_page_revision;
  if (!expected || revision?.content_hash !== expected.content_hash || revision.len_bytes !== expected.len_bytes) return null;
  const bytes = new TextEncoder().encode(text);
  const { start, end } = handle.block_span;
  if (bytes.length !== expected.len_bytes || start < 0 || start >= end || end > bytes.length) return null;
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  const units = (slice) => decoder.decode(slice).replaceAll("\r\n", "\n").length;
  try {
    const anchor = units(bytes.subarray(0, start));
    return { anchor, head: anchor + units(bytes.subarray(start, end)) };
  } catch {
    return null;
  }
}

export function sourceLabel(source) {
  return source.page_id.replace(/^(pages|stream):/, "").replaceAll("/", " / ");
}

// A rehype transform keeps ordinary Markdown links and code intact. Only
// source numbers from the current answer can become navigation controls.
export function linkNoteCitations(node, cited) {
  if (!node.children || ["a", "pre", "code", "button"].includes(node.tagName)) return;
  node.children = node.children.flatMap((child) => {
    if (child.type !== "text") {
      linkNoteCitations(child, cited);
      return [child];
    }
    return child.value.split(/(\[[1-9]\d*\])/).filter(Boolean).map((value) => {
      const text = { type: "text", value };
      const source = cited.find((s) => s.cited && value === `[${s.number}]`);
      return source ? {
        type: "element", tagName: "button", properties: { sourceNumber: source.number }, children: [text],
      } : text;
    });
  });
}

export function applySyncedAiChatSession(current, id, session) {
  if (current.isPrivate || current.sending || current.loadingSession || current.sessionId !== id) return current;
  return {
    ...current,
    sessionId: session?.session_id ?? "",
    sessionTitle: session?.title ?? "New chat",
    messages: session?.messages ?? [],
    previewSummary: session?.preview_summary ?? "",
    truncated: Boolean(session?.truncated),
    retryMessage: "",
    retryFromIndex: null,
    draft: current.draft || current.retryMessage,
    error: session ? "" : "This conversation was deleted on another device.",
  };
}
