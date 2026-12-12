import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { readFileSync } from "node:fs";

function localModelNotices() {
  const model = "@jee1/memento-embedding-e5-small-ko-v2";
  return {
    name: "local-model-notices",
    generateBundle() {
      const notices = [model + "/NOTICE", model + "/LICENSE", "@huggingface/tokenizers/LICENSE"]
        .map((file) => readFileSync(new URL("./node_modules/" + file, import.meta.url), "utf8"));
      this.emitFile({ type: "asset", fileName: "model-notices.txt", source: notices.join("\n\n") });
    },
  };
}

const tauriDevHost = process.env.TAURI_DEV_HOST;

export default defineConfig({
  plugins: [react(), localModelNotices()],
  worker: { format: "es" },
  server: {
    host: tauriDevHost || "0.0.0.0",
    port: 1420,
    strictPort: true,
    hmr: tauriDevHost
      ? {
        protocol: "ws",
        host: tauriDevHost,
        port: 1421,
        clientPort: 1421,
      }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
