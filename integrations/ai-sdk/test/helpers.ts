import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach } from "vitest";
import { stmt, type Database } from "@tiramemsu/node";
import { createTiramemsuMemory, type MemoryOptions } from "../src/index.js";

const dirs: string[] = [];

afterEach(() => {
  while (dirs.length > 0) rmSync(dirs.pop() as string, { recursive: true, force: true });
});

/** A fresh directory, removed after the test. */
export function tempDir(): string {
  const d = mkdtempSync(join(tmpdir(), "tm-ai-sdk-"));
  dirs.push(d);
  return d;
}

/** A memory on a new file in a fresh directory. */
export function newMemory(options: Omit<MemoryOptions, "path" | "db"> = {}) {
  const dir = tempDir();
  return createTiramemsuMemory({ path: join(dir, "memory.tm"), author: "app", source: "chat", ...options });
}

/** Options for calling a tool's `execute` directly. */
export const CALL = { toolCallId: "call-1", messages: [] } as never;

/** The objects of the live `(stmt(eid), p, ?)` layers. */
export function layers(db: Database, eid: number, p: string): unknown[] {
  return db
    .now()
    .triples({ s: stmt(eid), p: { iri: p } })
    .map((r) => r.o);
}

/** Every statement ever written. */
export function statementCount(db: Database): number {
  return db.history().triples({}).length;
}

/**
 * A toy embedder: 4 dimensions, one per topic, so texts that share no word
 * can still be near (coffee and espresso are one topic).
 */
export async function topicEmbed(texts: string[]): Promise<number[][]> {
  const topics = [/coffee|espresso|latte/i, /tea|matcha/i, /work|acme|globex|job/i];
  return texts.map((t) => {
    const v = topics.map((re) => (re.test(t) ? 1 : 0));
    v.push(v.some((x) => x === 1) ? 0 : 1);
    return v;
  });
}
