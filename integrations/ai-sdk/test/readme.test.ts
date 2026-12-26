// Every TypeScript block of the README runs, in its own empty directory.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { tempDir } from "./helpers.js";

const readme = readFileSync(new URL("../README.md", import.meta.url), "utf8");
const blocks = [...readme.matchAll(/```ts\n([\s\S]*?)```/g)].map((m) => m[1]);
const scratch = new URL("./.doc-blocks/", import.meta.url);

describe("README", () => {
  it("has TypeScript examples", () => {
    expect(blocks.length).toBeGreaterThanOrEqual(6);
  });

  blocks.forEach((code, i) => {
    it(`block ${i + 1} runs`, async () => {
      mkdirSync(scratch, { recursive: true });
      const file = join(scratch.pathname, `block-${i + 1}.ts`);
      writeFileSync(file, `${code}\nexport {};\n`);
      const cwd = process.cwd();
      const log = vi.spyOn(console, "log").mockImplementation(() => {});
      process.chdir(tempDir());
      let printed: unknown[][];
      try {
        await import(`${pathToFileURL(file).href}?run=${Date.now()}`);
      } finally {
        process.chdir(cwd);
        printed = log.mock.calls;
        log.mockRestore();
      }
      // the outputs the README states in comments
      if (code.includes('{ entity: "Porto" }')) {
        expect(printed[0][0]).toEqual({ entity: "Porto" });
        expect(printed[0][1]).toMatchObject({ confidence: 0.9, confirmations: 0 });
        expect(printed[1][0]).toEqual({ entity: "Lisbon" });
      }
      if (code.includes("// 0 1")) expect(printed[0]).toEqual([0, 1]);
      if (code.includes('// [ "text", "vector" ]')) expect(printed[0][0]).toEqual(["text", "vector"]);
      if (code.includes("// true null")) expect(printed[0]).toEqual([true, null]);
    });
  });
});
