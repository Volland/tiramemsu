// AI SDK tools over the memory (design A1, A2, A5, A6).
import { jsonSchema, tool } from "ai";
import { MemoryError } from "./names.js";
import type { Scope, TiramemsuMemory } from "./memory.js";

const TIME = { type: ["string", "number"], description: "An RFC 3339 instant or epoch milliseconds." } as const;

const OBJECT = {
  description: 'The value: a string, number or boolean, or { "entity": name } for a thing with a name.',
  anyOf: [
    { type: "string" },
    { type: "number" },
    { type: "boolean" },
    { type: "object", properties: { entity: { type: "string" } }, required: ["entity"], additionalProperties: false },
  ],
} as const;

export const DESCRIPTIONS = {
  recall_memory:
    "Recall what is remembered about the user and the topic. Returns ranked memories, each with its id and evidence " +
    "(confidence or null, confirmations, number of authors, when it was added). Recall before answering from memory.",
  remember:
    "Remember a fact (subject, predicate, object) or a note (text) about the user. Give a confidence from 0 to 1 and a " +
    "source when you know them. Remembering a fact that is already remembered confirms it.",
  correct_memory:
    "Correct a remembered fact by its id: a new object or valid time, with the reason. The old fact is kept in history " +
    "and can still be read as of an earlier time; the corrected fact gets a new id.",
  forget_memory:
    "Forget a memory by its id, with the reason. The memory stops being recalled now, but nothing is deleted: it stays " +
    "in history and can be read as of an earlier time, together with the reason it was forgotten.",
} as const;

type ToolOutput<T> = T | { error: { code: string; message: string } };

async function run<T>(f: () => Promise<T> | T): Promise<ToolOutput<T>> {
  try {
    return await f();
  } catch (e) {
    if (e instanceof MemoryError) return { error: { code: e.code, message: e.message } };
    throw e;
  }
}

/** The memory tools of one scope, for `generateText`, `streamText` or `ToolLoopAgent`. */
export function memoryTools(memory: TiramemsuMemory, scope: Scope) {
  return {
    recall_memory: tool({
      description: DESCRIPTIONS.recall_memory,
      inputSchema: jsonSchema<{ query: string; limit?: number; scope?: "thread" | "user" }>({
        type: "object",
        properties: {
          query: { type: "string", description: "What to recall, in words." },
          limit: { type: "integer", minimum: 1, maximum: 100 },
          scope: { type: "string", enum: ["thread", "user"], description: '"user" also reads the user\'s other threads.' },
        },
        required: ["query"],
        additionalProperties: false,
      }),
      execute: (input) => run(() => memory.recall(scope, input)),
    }),
    remember: tool({
      description: DESCRIPTIONS.remember,
      inputSchema: jsonSchema<Record<string, unknown>>({
        type: "object",
        properties: {
          subject: { type: "string", description: "Who or what the fact is about, by name." },
          predicate: { type: "string", description: "The relation, as one word such as worksAt." },
          object: OBJECT,
          text: { type: "string", description: "A note instead of a fact." },
          confidence: { type: "number", minimum: 0, maximum: 1 },
          source: { type: "string", description: "Where this comes from, in words." },
          validFrom: TIME,
          validTo: TIME,
        },
        additionalProperties: false,
      }),
      execute: (input) => run(() => memory.remember(scope, input as never)),
    }),
    correct_memory: tool({
      description: DESCRIPTIONS.correct_memory,
      inputSchema: jsonSchema<Record<string, unknown>>({
        type: "object",
        properties: {
          id: { type: "integer", description: "The id of the memory to correct." },
          object: OBJECT,
          validFrom: TIME,
          validTo: TIME,
          reason: { type: "string", description: "Why it is corrected." },
        },
        required: ["id", "reason"],
        additionalProperties: false,
      }),
      execute: (input) => run(() => memory.correct(scope, input as never)),
    }),
    forget_memory: tool({
      description: DESCRIPTIONS.forget_memory,
      inputSchema: jsonSchema<Record<string, unknown>>({
        type: "object",
        properties: {
          id: { type: "integer", description: "The id of the memory to forget." },
          reason: { type: "string", description: "Why it is forgotten." },
        },
        required: ["id", "reason"],
        additionalProperties: false,
      }),
      execute: (input) => run(() => memory.forget(scope, input as never)),
    }),
  };
}
