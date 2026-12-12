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
    retrieval: null,
    searchNotice: "",
    webSearch: false,
    retryMessage: "",
    retryFromIndex: null,
    responseStatus: "",
    presentation: "desktop",
    sessionId: "",
    sessionTitle: "",
    isPrivate: false,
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
    retrieval: null,
    searchNotice: "",
    webSearch: false,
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
    webSearch: retry ? state.webSearch : false,
    sending: true,
    requestReady: false,
    retrieval: null,
    searchNotice: "",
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

const retrievalModes = new Map([
  ["initial", "Initial search"],
  ["search", "Searched again"],
  ["links", "Checked linked notes"],
  ["timeline", "Checked the timeline"],
  ["read", "Requested a longer excerpt"],
  ["unavailable", "Lookup unavailable"],
]);

const preparationModes = new Map([
  ["planning", "Planning the search…"],
  ["indexing", "Indexing notes…"],
  ["embedding_unavailable", "Semantic search unavailable. Using keywords and links."],
  ["plan_unavailable", "Search planning unavailable. Using basic search."],
]);

// Progress is transient. Keep only counts and a known operation, never the
// user's search terms, paths or additional fields from an event.
export function applyAiChatRetrieval(state, event) {
  if (!state.sending || state.stopping || !state.requestId || event?.request_id !== state.requestId) return state;
  const { mode, round, added, total } = event;
  if (![round, added, total].every((n) => Number.isSafeInteger(n) && n >= 0) || added > total) return state;
  const pastPreparation = retrievalModes.has(state.retrieval?.mode);
  // Planning and indexing can both report progress before retrieval round zero.
  if (preparationModes.has(mode)) {
    if (pastPreparation || round !== 0) return state;
    if (mode === "embedding_unavailable" || mode === "plan_unavailable") {
      const memoryNotice = state.isPrivate ? "" : " This message won’t update memory.";
      const warning = preparationModes.get(mode) + (mode === "plan_unavailable" ? memoryNotice : "");
      const searchNotice = state.searchNotice && state.searchNotice !== warning
        ? "Search planning and semantic search unavailable. Using basic search." + memoryNotice
        : warning;
      return { ...state, retrieval: null, searchNotice };
    }
    return { ...state, retrieval: { mode, round, added, total } };
  }
  if (!retrievalModes.has(mode) || (pastPreparation && round <= state.retrieval.round)) return state;
  // A tool call can follow a streamed preamble. Replace only this pending
  // answer, never an earlier message or the user's draft.
  const last = state.messages.at(-1);
  const messages = round > 0 && last?.role === "assistant" && last.content
    ? [...state.messages.slice(0, -1), { ...last, content: "" }]
    : state.messages;
  return { ...state, messages, retrieval: { mode, round, added, total } };
}

export function retrievalStatus(progress) {
  if (!progress) return "Searching notes…";
  const { mode, added, total } = progress;
  if (mode === "indexing" && total) return `Indexing notes · ${added}/${total}`;
  if (preparationModes.has(mode)) return preparationModes.get(mode);
  const count = `${total} excerpt${total === 1 ? "" : "s"}`;
  if (mode === "initial") return total ? `Reviewing ${count}` : "No excerpts found yet";
  const change = (mode === "read" || mode === "unavailable") ? "" : added ? ` · +${added}` : " · No new excerpts";
  return `${retrievalModes.get(mode)}${change} · ${count} total`;
}

export function shouldShowAiChatPreview(state) {
  return Boolean(state?.previewSummary);
}

// Navigation never influences retrieval. Web access is a per-message choice.
export function aiChatView(root, today, webSearch = false) {
  return { root: root.replaceAll("\\", "/"), today, web_search: webSearch === true };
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

const sourceReasons = new Map([
  ["match", "Top match"],
  ["additional match", "Search match"],
  ["semantic match", "Similar meaning"],
  ["period", "Date range"],
  ["outside period", "Outside requested dates"],
  ["page", "Requested page"],
  ["similar", "Similar note"],
  ["shared topic", "Shared topic"],
  ["linked reference", "Linked reference"],
  ["prior topic", "Follow-up to a citation"],
  ["page hierarchy", "Page hierarchy"],
  ["related context", "Related context"],
  ["same-day background", "Same day · order unknown"],
  ["agent search", "Follow-up search"],
  ["agent links", "Followed a link"],
  ["agent timeline", "Followed the timeline"],
]);

export function sourceReason(source) {
  return sourceReasons.get(source.reason) ?? source.reason ?? "";
}

export function filterSources(sources, filter) {
  const query = filter.trim().toLowerCase();
  if (!query) return sources;
  const number = /^(?:#(\d+)|\[(\d+)\])$/.exec(query);
  if (number) return sources.filter((s) => s.number === Number(number[1] ?? number[2]));
  return sources.filter((s) => {
    const label = `${s.page_id} ${sourceLabel(s)} ${sourceReason(s)}`.toLowerCase();
    return label.includes(query) || label.includes(query.replaceAll("-", "_"));
  });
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
    searchNotice: "",
    webSearch: session ? current.webSearch : false,
    error: session ? "" : "This conversation was deleted on another device.",
  };
}
