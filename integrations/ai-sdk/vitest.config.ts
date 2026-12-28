import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));

export default defineConfig({
  resolve: {
    alias: [
      // the README imports the package by name; the doc test runs it against the sources
      { find: /^@tiramemsu\/ai-sdk\/middleware$/, replacement: here("./src/middleware.ts") },
      { find: /^@tiramemsu\/ai-sdk$/, replacement: here("./src/index.ts") },
      { find: /^@ai-sdk\/anthropic$/, replacement: here("./test/stubs/anthropic.ts") },
    ],
  },
  test: { include: ["test/**/*.test.ts"], testTimeout: 30000, pool: "forks" },
});
