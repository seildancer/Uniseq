import { createEncoder } from "./encoder.js";
import modelUrl from "@jee1/memento-embedding-e5-small-ko-v2/multilingual-e5-small-ko-v2/onnx/model_quantized.onnx?url";
import tokenizerUrl from "@jee1/memento-embedding-e5-small-ko-v2/multilingual-e5-small-ko-v2/tokenizer.json?url";
import config from "@jee1/memento-embedding-e5-small-ko-v2/multilingual-e5-small-ko-v2/tokenizer_config.json";
import wasmUrl from "../../node_modules/onnxruntime-web/dist/ort-wasm-simd-threaded.wasm?url";

async function load() {
  const [model, tokenizer] = await Promise.all([fetch(modelUrl), fetch(tokenizerUrl)]);
  if (!model.ok || !tokenizer.ok) throw new Error("Missing local model");
  return createEncoder({
    model: new Uint8Array(await model.arrayBuffer()),
    tokenizer: await tokenizer.json(),
    config,
    wasm: new URL(wasmUrl, self.location.href).href,
  });
}

let encoder;
let queue = Promise.resolve();
self.onmessage = ({ data: { id, texts, query } }) => {
  queue = queue.then(async () => {
    const encode = await (encoder ??= load());
    const vectors = [];
    for (const text of texts) vectors.push(await encode(text, query));
    self.postMessage({ id, vectors });
  }).catch(() => self.postMessage({ id, failed: true }));
};
