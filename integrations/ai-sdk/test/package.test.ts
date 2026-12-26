import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { generateText, stepCountIs } from "ai";
import { MockLanguageModelV4 } from "ai/test";
import { Database } from "@tiramemsu/node";
import { createTiramemsuMemory, decodeName, encodeName, threadLabel } from "../src/index.js";
import { tempDir } from "./helpers.js";

const usage = {
  inputTokens: { total: 1, noCache: 1, cacheRead: undefined, cacheWrite: undefined },
  outputTokens: { total: 1, text: 1, reasoning: undefined },
};

function toolCall(id: string, toolName: string, input: unknown) {
  return {
    content: [{ type: "tool-call" as const, toolCallId: id, toolName, input: JSON.stringify(input) }],
    finishReason: { unified: "tool-calls" as const, raw: undefined },
    usage,
    warnings: [],
  };
}

describe("names", () => {
  it("percent-encodes every byte outside the unreserved set, injectively", () => {
    expect(encodeName("alice")).toBe("alice");
    expect(encodeName("Mary Ann")).toBe("Mary%20Ann");
    expect(encodeName("a/b")).toBe("a%2Fb");
    expect(encodeName("x%y")).toBe("x%25y");
    expect(encodeName("café")).toBe("caf%C3%A9");
    expect(encodeName("a.b_c~d-e")).toBe("a.b_c~d-e");
    for (const n of ["Mary Ann", "a/b", "x%y", "café", "日本"]) expect(decodeName(encodeName(n))).toBe(n);
    expect(encodeName("a b")).not.toBe(encodeName("a%20b"));
  });

  it("derives a valid fork label from any thread id", () => {
    expect(threadLabel("t1")).toBe("thread-t1");
    const odd = threadLabel("chat/42 ü");
    expect(odd).toMatch(/^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$/);
    expect(odd).not.toBe(threadLabel("chat-42 ü"));
    expect(threadLabel("x".repeat(100)).length).toBeLessThanOrEqual(64);
  });
});

describe("Package over the Node binding", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Package over the Node binding#Tools in an agent]] {level: integration}
  it("runs remember then recall_memory from generateText against the file", async () => {
    const memory = createTiramemsuMemory({ path: join(tempDir(), "memory.tm"), author: "app" });
    const model = new MockLanguageModelV4({
      doGenerate: [
        toolCall("c1", "remember", { subject: "alice", predicate: "worksAt", object: { entity: "acme" } }),
        toolCall("c2", "recall_memory", { query: "alice" }),
        { content: [{ type: "text", text: "Alice works at Acme." }], finishReason: { unified: "stop", raw: undefined }, usage, warnings: [] },
      ],
    });
    const result = await generateText({
      model,
      tools: memory.tools({ userId: "u1" }),
      prompt: "Remember that Alice works at Acme, then tell me where she works.",
      stopWhen: stepCountIs(5),
    });
    expect(result.text).toBe("Alice works at Acme.");
    const remembered = result.steps[0].toolResults[0].output as { id: number; new: boolean };
    expect(remembered.new).toBe(true);
    const recalled = result.steps[1].toolResults[0].output as { hits: Array<{ id: number; subject: string; predicate: string; object: unknown }> };
    expect(recalled.hits[0]).toMatchObject({ id: remembered.id, subject: "alice", predicate: "worksAt", object: { entity: "acme" } });
    // the fact is in the file
    const again = Database.open(memory.db.info().path);
    expect(again.now().triples({ s: { iri: "urn:tiramemsu:ai:alice" } })).toHaveLength(1);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Package over the Node binding#Existing database]] {level: unit}
  it("uses an open Database without opening a second handle", async () => {
    const db = Database.open(join(tempDir(), "memory.tm"));
    const open = vi.spyOn(Database, "open");
    const memory = createTiramemsuMemory({ db });
    expect(memory.db).toBe(db);
    const { id } = await memory.remember({ userId: "u1" }, { text: "prefers window seats" });
    expect(open).not.toHaveBeenCalled();
    // the write is visible through the caller's handle at once
    expect(db.now().triples({ o: "prefers window seats" }).map((r) => r.eid)).toEqual([id]);
    open.mockRestore();
  });

  it("refuses both a path and a db, and neither", () => {
    const db = Database.open(join(tempDir(), "memory.tm"));
    expect(() => createTiramemsuMemory({ db, path: "x.tm" })).toThrow(/not both/);
    expect(() => createTiramemsuMemory({})).toThrow(/path or db/);
  });
});
