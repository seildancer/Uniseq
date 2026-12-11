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
