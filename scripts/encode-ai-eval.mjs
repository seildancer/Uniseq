// Used by the Rust integration test with synthetic inputs only. No downloads.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createEncoder } from "../web/src/search/encoder.js";

const modules = new URL("../web/node_modules/", import.meta.url);
const model = new URL("@jee1/memento-embedding-e5-small-ko-v2/multilingual-e5-small-ko-v2/", modules);
const read = (path) => readFileSync(new URL(path, model));
const encode = await createEncoder({
  model: new Uint8Array(read("onnx/model_quantized.onnx")),
  tokenizer: JSON.parse(read("tokenizer.json")),
  config: JSON.parse(read("tokenizer_config.json")),
  wasm: fileURLToPath(new URL("onnxruntime-web/dist/ort-wasm-simd-threaded.wasm", modules)),
});
const inputs = JSON.parse(readFileSync(0, "utf8"));
const vectors = [];
for (const [text, query] of inputs) vectors.push(await encode(text, query));
process.stdout.write(JSON.stringify(vectors));
