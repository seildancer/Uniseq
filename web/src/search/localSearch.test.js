import assert from "node:assert/strict";
import test from "node:test";
import { startLocalSearch } from "./localSearch.js";

function searchHarness({ temporary = false, failed = false, stalled = false } = {}) {
  const commands = [];
  const messages = [];
  const statuses = [];
  let ready = false;
  const worker = {
    postMessage(data) {
      messages.push(data);
      if (stalled) return;
      queueMicrotask(() => {
        this.onmessage({ data: { id: data.id, failed, vectors: data.texts.map(() => data.query ? [2] : [1]) } });
      });
    },
    terminate() { this.terminated = true; },
  };
  const client = startLocalSearch({
    root: "/work",
    temporary,
    makeWorker: () => worker,
    onStatus: (status) => statuses.push(status),
    invoke: async (name, args) => {
      commands.push([name, args]);
      if (name === "release_ai_embeddings") return;
      assert.equal(name, "ai_embedding_batch");
      if (args.completed) ready = true;
      return { ticket: String(commands.length), total: 1, remaining: Number(!ready), texts: ready ? [] : ["note"] };
    },
  });
  return { client, commands, messages, statuses, worker };
}

test("index batches cache only passages and any question vector stays separate", async () => {
  const { client, commands, messages, statuses, worker } = searchHarness({ temporary: true });
  const result = await client.query("private question", new AbortController().signal);
  assert.deepEqual(result, { embedding: [2], indexing: false });
  assert.deepEqual(commands[1][1].completed, { ticket: "1", vectors: [[1]] });
  assert.ok(commands.every(([, args]) => args.temporary && args.root === "/work"));
  assert.ok(!JSON.stringify(commands).includes("private question"));
  assert.deepEqual(messages.map(({ query }) => query), [false, true]);
  assert.equal(statuses.at(-1), "");
  await client.query("another question", new AbortController().signal);
  assert.deepEqual(messages.map(({ query }) => query), [false, true, true]);
  client.close();
  assert.equal(worker.terminated, true);
  assert.equal(commands.at(-1)[0], "release_ai_embeddings");
});

test("worker failure releases the queue and permits lexical retrieval", async () => {
  const { client, statuses, worker } = searchHarness({ failed: true });
  assert.deepEqual(await client.query("anything", new AbortController().signal), {});
  assert.equal(worker.terminated, true);
  assert.match(statuses.at(-1), /text and links/);
  assert.deepEqual(await client.query("next", new AbortController().signal), {});
});

test("stop during model loading does not forward a cancelled question", async () => {
  const { client, messages } = searchHarness({ stalled: true });
  const controller = new AbortController();
  const result = client.query("never encoded", controller.signal);
  controller.abort();
  assert.deepEqual(await result, {});
  client.close();
  assert.ok(messages.every(({ query }) => !query));
});

test("closing before the first index response releases just that ticket", async () => {
  const { client, commands, messages } = searchHarness();
  client.close();
  await Promise.resolve();
  assert.equal(messages.length, 0);
  assert.deepEqual(commands.at(-1), ["release_ai_embeddings", { root: "/work", ticket: "1" }]);
});
