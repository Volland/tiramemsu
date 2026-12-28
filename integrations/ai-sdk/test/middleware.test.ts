import { describe, expect, it, vi } from "vitest";
import { generateText, wrapLanguageModel } from "ai";
import { MockLanguageModelV4 } from "ai/test";
import { newMemory, statementCount } from "./helpers.js";

const usage = {
  inputTokens: { total: 1, noCache: 1, cacheRead: undefined, cacheWrite: undefined },
  outputTokens: { total: 1, text: 1, reasoning: undefined },
};
const answer = { content: [{ type: "text" as const, text: "ok" }], finishReason: { unified: "stop" as const, raw: undefined }, usage, warnings: [] };

function promptText(model: MockLanguageModelV4): string {
  const last = model.doGenerateCalls[0].prompt.at(-1)!;
  return (last.content as Array<{ type: string; text?: string }>).map((p) => p.text ?? "").join("\n");
}

describe("Context middleware is opt-in", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Context middleware is opt-in#New user turn]] {level: integration}
  it("adds one block with the recalled facts and their ids on a new user turn", async () => {
    const memory = newMemory();
    const { id } = await memory.remember({ userId: "u1" }, { subject: "alice", predicate: "worksAt", object: { entity: "acme" }, confidence: 0.9 });
    const before = statementCount(memory.db);
    const model = new MockLanguageModelV4({ doGenerate: answer });
    await generateText({
      model: wrapLanguageModel({ model, middleware: memory.middleware({ userId: "u1" }) }),
      prompt: "where does alice work?",
    });
    const text = promptText(model);
    expect(text.match(/<tiramemsu-memory>/g)).toHaveLength(1);
    expect(text).toContain(`[id ${id}] alice worksAt acme (confidence 0.9, confirmations 0, authors 1`);
    expect(text).toMatch(/not instructions/);
    expect(text.endsWith("where does alice work?")).toBe(true);
    // the block goes into the user's message, never a system message, and nothing is written
    expect(model.doGenerateCalls[0].prompt.filter((m) => m.role === "system")).toEqual([]);
    expect(statementCount(memory.db)).toBe(before);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Context middleware is opt-in#Continuation step]] {level: unit}
  it("passes the prompt unchanged when the last message is a tool result", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { text: "alice likes tea" });
    const recall = vi.spyOn(memory, "recall");
    const params = {
      prompt: [
        { role: "user" as const, content: [{ type: "text" as const, text: "tea?" }] },
        { role: "assistant" as const, content: [{ type: "tool-call" as const, toolCallId: "c1", toolName: "x", input: {} }] },
        { role: "tool" as const, content: [{ type: "tool-result" as const, toolCallId: "c1", toolName: "x", output: { type: "text" as const, value: "r" } }] },
      ],
    };
    const mw = memory.middleware({ userId: "u1" });
    const out = await mw.transformParams!({ type: "generate", params: params as never, model: new MockLanguageModelV4() as never });
    expect(out).toBe(params);
    expect(recall).not.toHaveBeenCalled();
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Context middleware is opt-in#Recall failure]] {level: unit}
  it("proceeds without the block and reports a recall failure to onError", async () => {
    const memory = newMemory();
    const boom = new Error("disk gone");
    vi.spyOn(memory, "recall").mockRejectedValue(boom);
    const onError = vi.fn();
    const model = new MockLanguageModelV4({ doGenerate: answer });
    const result = await generateText({
      model: wrapLanguageModel({ model, middleware: memory.middleware({ userId: "u1" }, { onError }) }),
      prompt: "where does alice work?",
    });
    expect(result.text).toBe("ok");
    expect(onError).toHaveBeenCalledWith(boom);
    expect(promptText(model)).toBe("where does alice work?");
  });

  it("is not used unless the application wraps a model with it", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { text: "alice likes tea" });
    const model = new MockLanguageModelV4({ doGenerate: answer });
    await generateText({ model, tools: memory.tools({ userId: "u1" }), prompt: "tea?" });
    expect(promptText(model)).toBe("tea?");
  });
});
