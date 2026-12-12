import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_AI_CHAT_MODEL,
  appendAiChatMessage,
  appendAiChatDelta,
  applyAiChatRetrieval,
  beginAiChatResponse,
  createClosedAiChatState,
  applyOpenedAiChatSession,
  applySyncedAiChatSession,
  aiChatView,
  filterSources,
  linkNoteCitations,
  retrievalStatus,
  sourceReason,
  sourceSelection,
  applyLoadedAiChatSession,
  createOpeningAiChatState,
  normalizeAiChatModel,
  reopenAiChatState,
  resolveAiChatModel,
  resolveAiChatPresentation,
  shouldShowAiChatPreview,
} from "./aiChat.js";

test("opening a new AI session discards prior transcript state", () => {
  const prior = appendAiChatMessage(
    appendAiChatMessage(
      applyOpenedAiChatSession(
        {
          session_id: "ai-session-1",
          preview_summary: "Old preview",
          truncated: false,
        },
        false,
        "test-key",
        "gpt-6.1-sol",
      ),
      "user",
      "First question",
    ),
    "assistant",
    "First answer",
  );

  const reopened = applyOpenedAiChatSession(
    {
      session_id: "",
      preview_summary: "Fresh preview",
      truncated: true,
    },
    false,
    "test-key",
    "gpt-6.1-sol",
  );

  assert.equal(prior.messages.length, 2);
  assert.equal(reopened.messages.length, 0);
  assert.equal(reopened.sessionId, "");
  assert.equal(reopened.previewSummary, "Fresh preview");
  assert.equal(reopened.truncated, true);
  assert.equal(reopened.isPrivate, false);
  assert.equal(reopened.apiKey, "test-key");
  assert.equal(reopened.model, "gpt-6.1-sol");
});

test("preview summary is available before the first message is sent", () => {
  const opening = createOpeningAiChatState(false, "test-key", "gpt-6-luna");
  const opened = applyOpenedAiChatSession(
    {
      session_id: "",
      preview_summary:
        "Start chat based on journals from 2026-05-20 to 2026-05-21.",
      truncated: false,
    },
    false,
    "test-key",
    "gpt-6-luna",
  );

  assert.equal(shouldShowAiChatPreview(opening), false);
  assert.equal(shouldShowAiChatPreview(opened), true);
  assert.equal(opened.sessionId, "");
  assert.equal(opened.isPrivate, false);
  assert.equal(opened.messages.length, 0);
  assert.equal(opening.apiKey, "test-key");
  assert.equal(opening.model, "gpt-6-luna");
});

test("private sessions stay marked private across open and reopen state helpers", () => {
  const opened = applyOpenedAiChatSession(
    {
      session_id: "ai-private-session-1",
      title: "Private chat",
      is_private: true,
      preview_summary: "Private preview",
      truncated: false,
      messages: [],
    },
    true,
    "test-key",
    "gpt-6-luna",
  );

  const closed = { ...opened, isOpen: false, error: "stale" };
  const reopened = reopenAiChatState(closed, true);

  assert.equal(opened.isPrivate, true);
  assert.equal(reopened.isOpen, true);
  assert.equal(reopened.isPrivate, true);
  assert.equal(reopened.error, "stale");
  assert.equal(reopened.presentation, "mobile");
});

test("chat stays closed by default and collapsing does not lose an active response", () => {
  const closed = createClosedAiChatState("key");
  assert.equal(closed.isOpen, false);
  const sending = beginAiChatResponse(
    { ...closed, isOpen: true },
    "Question",
    "request-1",
  );
  const collapsed = { ...sending, isOpen: false };
  const updated = appendAiChatDelta(collapsed, "request-1", "Partial answer");
  const reopened = reopenAiChatState(updated, false);
  assert.equal(updated.isOpen, false);
  assert.equal(reopened.sending, true);
  assert.equal(reopened.messages.at(-1).content, "Partial answer");
  assert.equal(reopened.requestId, "request-1");
});

test("stream deltas are isolated by request and late events cannot corrupt a finished chat", () => {
  const state = beginAiChatResponse(
    createClosedAiChatState(),
    "Question",
    "current",
  );
  assert.equal(appendAiChatDelta(state, "old", "Wrong answer"), state);
  const ready = appendAiChatDelta(state, "current", "");
  assert.equal(ready.requestReady, true);
  const partial = appendAiChatDelta(ready, "current", "Hello ");
  assert.equal(
    appendAiChatDelta(partial, "current", "world").messages.at(-1).content,
    "Hello world",
  );
  const finished = { ...partial, sending: false };
  assert.equal(appendAiChatDelta(finished, "current", "late"), finished);
});

test("retrieval rounds replace only the current assistant preamble and never store additional event data", () => {
  const prior = appendAiChatMessage(createClosedAiChatState(), "assistant", "Previous answer");
  const start = beginAiChatResponse({ ...prior, isPrivate: true }, "Question", "now");
  const initial = { request_id: "now", round: 0, mode: "initial", added: 1, total: 1 };
  const first = applyAiChatRetrieval(start, { ...initial, text: "private query" });
  assert.deepEqual(first.retrieval, { round: 0, mode: "initial", added: 1, total: 1 });
  assert.equal(retrievalStatus(first.retrieval), "Reviewing 1 excerpt");
  const preamble = appendAiChatDelta({ ...first, draft: "Next" }, "now", "Looking for links.");
  const links = { ...initial, round: 1, mode: "links", added: 4, total: 5 };
  const next = applyAiChatRetrieval(preamble, links);
  assert.deepEqual(next.messages.map((m) => m.content), ["Previous answer", "Question", ""]);
  assert.equal(next.isPrivate, true);
  assert.equal(next.draft, "Next");
  assert.match(retrievalStatus(next.retrieval), /linked notes.*\+4.*5 excerpts/);
  const final = appendAiChatDelta(next, "now", "Answer");
  for (const stale of [initial, links, { ...links, round: 2, request_id: "old" }]) {
    assert.equal(applyAiChatRetrieval(final, stale), final);
  }
  assert.equal(applyLoadedAiChatSession({}, final, false).retrieval, null);
  assert.equal(beginAiChatResponse(final, "Question", "retry", true).retrieval, null);
});

test("stopped requests and invalid retrieval notices cannot erase assistant text", () => {
  const first = beginAiChatResponse(createClosedAiChatState(), "Question", "now");
  const pending = appendAiChatDelta(first, "now", "Answer");
  const event = { request_id: "now", round: 2, mode: "read", added: 0, total: 9 };
  for (const state of [{ ...pending, stopping: true }, { ...pending, sending: false }, createClosedAiChatState()]) {
    assert.equal(applyAiChatRetrieval(state, event), state);
  }
  for (const invalid of [{ mode: "arbitrary" }, { added: 11 }, { total: -1 }, { round: undefined }]) {
    assert.equal(applyAiChatRetrieval(pending, { ...event, ...invalid }), pending);
  }
  assert.match(retrievalStatus(event), /longer excerpt.*9 excerpts/);
  assert.match(retrievalStatus({ ...event, mode: "timeline" }), /No new excerpts/);
  const unavailable = applyAiChatRetrieval(pending, { ...event, mode: "unavailable" });
  assert.equal(unavailable.messages.at(-1).content, "");
  assert.match(retrievalStatus(unavailable.retrieval), /Lookup unavailable/);
});

test("planning and indexing can report progress before the first retrieval round", () => {
  const start = beginAiChatResponse(createClosedAiChatState(), "Question", "now");
  const status = { request_id: "now", round: 0, mode: "planning", added: 0, total: 0 };
  const plan = applyAiChatRetrieval(start, { ...status, query: "private question" });
  assert.deepEqual(plan.retrieval, { round: 0, mode: "planning", added: 0, total: 0 });
  assert.match(retrievalStatus(plan.retrieval), /Planning/);
  const indexing = { ...status, mode: "indexing", added: 5, total: 10 };
  const first = applyAiChatRetrieval(plan, indexing);
  const second = applyAiChatRetrieval(first, { ...indexing, added: 9 });
  assert.match(retrievalStatus(second.retrieval), /Indexing.*9\/10/);
  const initial = applyAiChatRetrieval(second, { ...status, mode: "initial" });
  assert.equal(initial.retrieval.mode, "initial");
  assert.equal(applyAiChatRetrieval(initial, indexing), initial);
  assert.equal(applyAiChatRetrieval(initial, status), initial);
  assert.equal(applyAiChatRetrieval(plan, { ...indexing, round: 1 }), plan);
});

test("fallback notices survive retrieval but stay scoped to the current turn", () => {
  const start = beginAiChatResponse(createClosedAiChatState(), "Question", "now");
  const event = { request_id: "now", round: 0, added: 0, total: 0 };
  for (const [mode, notice] of [["plan_unavailable", /basic search/], ["embedding_unavailable", /Semantic search unavailable/]]) {
    const failed = applyAiChatRetrieval(start, { ...event, mode });
    assert.match(failed.searchNotice, notice);
    const first = applyAiChatRetrieval(failed, { ...event, mode: "initial" });
    assert.equal(first.searchNotice, failed.searchNotice);
    assert.equal(applyAiChatRetrieval(first, { ...event, mode }), first);
    assert.equal(beginAiChatResponse(first, "Another question", "next").searchNotice, "");
    assert.equal(applyLoadedAiChatSession({}, first, false).searchNotice, "");
  }
  const unplanned = applyAiChatRetrieval(start, { ...event, mode: "plan_unavailable" });
  assert.match(unplanned.searchNotice, /won’t update memory/);
  const temporary = applyAiChatRetrieval({ ...start, isPrivate: true }, { ...event, mode: "plan_unavailable" });
  assert.doesNotMatch(temporary.searchNotice, /memory/);
  const lexical = applyAiChatRetrieval(start, { ...event, mode: "embedding_unavailable" });
  assert.doesNotMatch(lexical.searchNotice, /memory/);
  const indexing = applyAiChatRetrieval(unplanned, { ...event, mode: "indexing" });
  const both = applyAiChatRetrieval(indexing, { ...event, mode: "embedding_unavailable" });
  assert.match(both.searchNotice, /planning and semantic search unavailable/);
  assert.match(both.searchNotice, /won’t update memory/);
});

test("filtering sources preserves original numbers and objects across pages, dates and search reasons", () => {
  const sources = [
    { number: 1, page_id: "pages:Atlas/Search", reason: "match", cited: true },
    { number: 10, page_id: "stream:work/2026_02_05", reason: "agent links" },
    { number: 72, page_id: "pages:검색/모바일", reason: "same-day background" },
  ];
  assert.equal(filterSources(sources, "   "), sources);
  for (const [query, index] of [["[1]", 0], ["#10", 1], ["2026-02-05", 1], ["followed a link", 1],
    ["Atlas / Search", 0], ["atlas/search", 0], ["모바일", 2]]) {
    const hits = filterSources(sources, query);
    assert.equal(hits.length, 1);
    assert.equal(hits[0], sources[index]);
  }
  assert.match(sourceReason(sources[2]), /order unknown/);
  assert.equal(sourceReason({ reason: "outside period" }), "Outside requested dates");
  assert.equal(sourceReason({ reason: "page" }), "Requested page");
  assert.equal(sourceReason({}), "");
  assert.deepEqual(filterSources(sources, "[9]"), []);
});

test("retry replaces the failed turn without duplicating questions or losing the next draft", () => {
  const prior = appendAiChatMessage(
    createClosedAiChatState(),
    "assistant",
    "Earlier answer",
  );
  const sending = beginAiChatResponse(prior, "Failed question", "first");
  const failed = {
    ...appendAiChatDelta(sending, "first", "Partial"),
    sending: false,
    draft: "Next question",
    error: "Disconnected",
  };
  const retry = beginAiChatResponse(failed, failed.retryMessage, "retry", true);
  assert.deepEqual(retry.messages, [
    { role: "assistant", content: "Earlier answer" },
    { role: "user", content: "Failed question" },
    { role: "assistant", content: "" },
  ]);
  assert.equal(retry.draft, "Next question");
  assert.equal(retry.error, "");
});

test("loading a legacy chat restores messages without reviving its scope", () => {
  const failed = {
    ...beginAiChatResponse(
      createClosedAiChatState(),
      "Failed question",
      "failed",
    ),
    sending: false,
    stopping: true,
    error: "Disconnected",
    responseStatus: "Response interrupted",
  };
  const loaded = applyLoadedAiChatSession(
    {
      session_id: "saved-chat",
      context_spec: { kind: "stream_single", stream_name: "diary" },
      messages: [{ role: "assistant", content: "Saved answer" }],
    },
    failed,
    false,
    "key",
  );
  assert.equal(loaded.retryMessage, "");
  assert.equal(loaded.retryFromIndex, null);
  assert.equal(loaded.requestId, "");
  assert.equal(loaded.stopping, false);
  assert.equal(loaded.responseStatus, "");
  assert.equal("contextSpec" in loaded, false);
  assert.deepEqual(loaded.messages, [
    { role: "assistant", content: "Saved answer" },
  ]);
});

test("resolveAiChatPresentation switches mobile sessions to full-screen mode", () => {
  assert.equal(resolveAiChatPresentation(false), "desktop");
  assert.equal(resolveAiChatPresentation(true), "mobile");
});

test("normalizeAiChatModel preserves newly discovered IDs across chat sessions", () => {
  assert.equal(createClosedAiChatState("", "gpt-7.1-terra").model, "gpt-7.1-terra");
  assert.equal(normalizeAiChatModel(""), DEFAULT_AI_CHAT_MODEL);
  assert.equal(normalizeAiChatModel("  gpt-6.1-sol  "), "gpt-6.1-sol");
});

test("resolveAiChatModel selects a model present in the current catalog", () => {
  const models = ["gpt-6.2-sol", "gpt-6.1-luna", "gpt-6-luna"];
  assert.equal(resolveAiChatModel("gpt-6-luna", models), "gpt-6-luna");
  assert.equal(resolveAiChatModel("gpt-5-luna", models), "gpt-6.1-luna");
  assert.equal(resolveAiChatModel("gpt-6.1-terra", models), "gpt-6.2-sol");
  assert.equal(resolveAiChatModel("gpt-6-luna", []), "");
});

test("search is independent of the open editor and web access requires an explicit choice", () => {
  const today = "2026_12_11";
  const expected = { root: "C:/notes", today, web_search: false };
  assert.deepEqual(aiChatView("C:\\notes", today), expected);
  assert.deepEqual(aiChatView("C:/notes", today, "true"), expected);
  assert.deepEqual(aiChatView("C:/notes", today, true), { ...expected, web_search: true });
});

test("web access only applies to the current draft and never carries to the next message or session", () => {
  const state = createClosedAiChatState();
  assert.equal(state.webSearch, false);
  const draft = { ...state, webSearch: true };
  const first = beginAiChatResponse(draft, "Question", "first");
  assert.equal(first.webSearch, false);
  assert.equal(applyLoadedAiChatSession({}, draft, false).webSearch, false);
  const next = { ...first, draft: "Next question", sending: false, webSearch: true };
  const retry = beginAiChatResponse(next, "Question", "retry", true);
  assert.equal(retry.webSearch, true);
  assert.equal(retry.draft, "Next question");
  assert.equal(applySyncedAiChatSession({ ...next, sessionId: "synced" }, "synced", null).webSearch, false);
});

test("a source selects the correct CodeMirror range with mixed line endings and multibyte text", () => {
  const prefix = "- 안녕🌐\r\n";
  const hit = "- second\n  - 📝";
  const text = prefix + hit + "\r\n- third";
  const length = (value) => new TextEncoder().encode(value).length;
  const revision = { len_bytes: length(text), content_hash: "123" };
  const handle = { block_span: { start: length(prefix), end: length(prefix + hit) }, source_page_revision: revision };
  const anchor = prefix.length - 1;
  assert.deepEqual(sourceSelection(text, revision, handle), { anchor, head: anchor + hit.length });
  assert.equal(sourceSelection(text, { ...revision, content_hash: "124" }, handle), null);
  assert.equal(sourceSelection(text, revision, { ...handle, block_span: { start: 3, end: 4 } }), null);
});

test("only validated answer citations become buttons, leaving Markdown links and code alone", () => {
  const text = { type: "text", value: "Evidence [2] [1] [9]" };
  const elements = ["a", "code", "pre"].map((tagName) => ({ tagName, children: [text] }));
  const tree = { children: [...elements, text] };
  linkNoteCitations(tree, [{ number: 2, cited: true }, { number: 1, cited: false }]);
  assert.deepEqual(tree.children.filter((n) => n.tagName === "button").map((n) => n.properties.sourceNumber), [2]);
  assert.ok(elements.every((el) => el.children[0] === text));
});

test("sync refresh keeps unsent text and cannot replace a temporary or in-flight conversation", () => {
  const current = { ...createClosedAiChatState(), sessionId: "saved", draft: "Unsent" };
  const next = { session_id: "saved", title: "New title", messages: [{ role: "user", content: "Synced" }] };
  const updated = applySyncedAiChatSession(current, "saved", next);
  assert.equal(updated.draft, current.draft);
  assert.equal(updated.isOpen, false);
  assert.deepEqual(updated.messages, next.messages);
  for (const state of [{ ...current, isPrivate: true }, { ...current, sending: true }, { ...current, sessionId: "another" }]) {
    assert.equal(applySyncedAiChatSession(state, "saved", next), state);
  }
  const deleted = applySyncedAiChatSession(updated, "saved", null);
  assert.equal(deleted.draft, current.draft);
  assert.equal(deleted.sessionId, "");
  assert.deepEqual(deleted.messages, []);
});
