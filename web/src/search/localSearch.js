// A worker only ever serves one workspace and privacy mode. Individual requests
// can fall back to the live text/relationship search without cancelling indexing.
export function startLocalSearch({ root, temporary, invoke, onStatus, makeWorker = () =>
  new Worker(new URL("./embedding.worker.js", import.meta.url), { type: "module" }) }) {
  let worker;
  let closed = false;
  let failed = false;
  let nextId = 0;
  let running;
  let total = 0;
  let ticket;
  function release() {
    if (ticket) void invoke("release_ai_embeddings", { root, ticket }).catch(() => {});
  }
  const pending = new Map();

  function stop(error = false) {
    if (closed) return;
    closed = true;
    failed = error;
    worker?.terminate();
    release();
    for (const finish of pending.values()) finish(null);
    pending.clear();
    if (error) onStatus("Local model unavailable. Searching by text and links.");
  }

  function encode(texts, query) {
    if (closed) return Promise.resolve(null);
    if (!worker) {
      worker = makeWorker();
      worker.onerror = () => stop(true);
      worker.onmessage = ({ data }) => {
        if (data.failed) return stop(true);
        pending.get(data.id)?.(data.vectors);
        pending.delete(data.id);
      };
    }
    const id = ++nextId;
    return new Promise((resolve) => {
      pending.set(id, resolve);
      worker.postMessage({ id, texts, query });
    });
  }

  async function index() {
    let completed = null;
    while (!closed) {
      const batch = await invoke("ai_embedding_batch", { root, completed, temporary });
      ticket = batch?.ticket;
      if (closed) return release();
      if (!batch?.texts) return stop(true);
      total = batch.total;
      if (!batch.remaining) {
        onStatus("");
        return;
      }
      onStatus(`Indexing notes on this device · ${total - batch.remaining}/${total}`);
      const vectors = await encode(batch.texts, false);
      if (!vectors || closed) return;
      completed = { ticket: batch.ticket, vectors };
    }
  }

  function refresh() {
    if (!running && !closed) {
      running = index().catch(() => stop(true)).finally(() => { running = null; });
    }
    return running;
  }

  refresh();
  return {
    close: () => stop(),
    async query(question, signal) {
      if (closed || signal.aborted) return {};
      const indexing = refresh();
      let timer;
      let abort;
      try {
        const result = await Promise.race([
          (async () => {
            // Small workspaces finish their first pass before the first answer.
            // Large ones continue in the background, even during a response.
            if (total <= 32) await indexing;
            if (closed || signal.aborted || !total) return {};
            const vectors = await encode([Array.from(question).slice(0, 1024).join("")], true);
            return { embedding: vectors?.[0], indexing: Boolean(running) };
          })(),
          new Promise((resolve) => {
            abort = () => resolve({});
            signal.addEventListener("abort", abort, { once: true });
            timer = setTimeout(() => resolve({ indexing: true }), 12000);
          }),
        ]);
        return failed ? {} : result;
      } catch {
        stop(true);
        return {};
      } finally {
        clearTimeout(timer);
        signal.removeEventListener("abort", abort);
      }
    },
  };
}
