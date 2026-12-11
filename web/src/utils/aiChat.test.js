import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_AI_CHAT_MODEL,
  appendAiChatMessage,
  appendAiChatDelta,
  beginAiChatResponse,
  createClosedAiChatState,
  applyOpenedAiChatSession,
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

test("retry replaces the failed turn without duplicating questions or losing the next draft", () => {
  const prior = appendAiChatMessage(
    createClosedAiChatState(),
    "assistant",
    "Earlier answer",
  );
  const sending = beginAiChatResponse(prior, "Failed question", "first");
test("loading a legacy chat restores messages without reviving its scope", () => {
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
