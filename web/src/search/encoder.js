import { Tokenizer } from "@huggingface/tokenizers";
import * as ort from "onnxruntime-web/wasm";

// Runs in a dedicated worker. Everything is provided by the app bundle.
// Keep preprocessing in sync with ai_index.rs and the cache version.
export async function createEncoder({ model, tokenizer, config, wasm }) {
  ort.env.wasm.numThreads = 1;
  ort.env.wasm.proxy = false;
  ort.env.wasm.wasmPaths = { wasm };
  const vocab = new Tokenizer(tokenizer, config);
  const session = await ort.InferenceSession.create(model, {
    executionProviders: ["wasm"],
    graphOptimizationLevel: "all",
  });
  return async (text, query) => {
    const { ids } = vocab.encode((query ? "query: " : "passage: ") + text);
    if (ids.length > 512) ids.splice(511, ids.length - 512);
    const input = (values) => new ort.Tensor("int64", BigInt64Array.from(values, BigInt), [1, ids.length]);
    const { last_hidden_state: output } = await session.run({
      input_ids: input(ids),
      attention_mask: input(ids.map(() => 1)),
      token_type_ids: input(ids.map(() => 0)),
    });
    // No padding for single inputs. L2-normalize the mean of all unmasked tokens.
    const vector = Array(384).fill(0);
    const values = output.data;
    for (let i = 0; i < values.length; i++) vector[i % vector.length] += values[i];
    output.dispose();
    const norm = Math.hypot(...vector);
    if (!Number.isFinite(norm) || !norm) throw new Error("Invalid local embedding");
    return vector.map((x) => x / norm);
  };
}
