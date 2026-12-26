// A stand-in for @ai-sdk/anthropic in the README doc test: a mock model that answers in text.
import { MockLanguageModelV4 } from "ai/test";

export function anthropic(modelId: string) {
  return new MockLanguageModelV4({
    modelId,
    doGenerate: {
      content: [{ type: "text", text: "a stub answer" }],
      finishReason: { unified: "stop", raw: undefined },
      usage: {
        inputTokens: { total: 1, noCache: 1, cacheRead: undefined, cacheWrite: undefined },
        outputTokens: { total: 1, text: 1, reasoning: undefined },
      },
      warnings: [],
    },
  });
}
