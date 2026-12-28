import { existsSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { newMemory, tempDir } from "./helpers.js";

describe("Threads can write to a branch", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Threads can write to a branch#Clean merge-back]] {level: integration}
  it("forks on the first write and merges a clean thread into the parent on close", async () => {
    const dir = join(tempDir(), "forks");
    const memory = newMemory({ branches: { dir } });
    const thread = { userId: "u1", threadId: "t1" };
    expect(memory.threadFork("t1")).toBeNull();
    const { id } = await memory.remember(thread, { text: "booked the 9:40 train" });
    const fork = memory.threadFork("t1");
    expect(fork?.label).toBe("thread-t1");
    expect(existsSync(fork!.path)).toBe(true);
    // the thread reads its branch; the parent does not have the write yet
    expect((await memory.recall(thread, { query: "train" })).hits.map((h) => h.id)).toEqual([id]);
    expect((await memory.recall({ userId: "u1" }, { query: "train", scope: "user" })).hits).toEqual([]);
    const closed = memory.closeThread("t1");
    expect(closed).toMatchObject({ threadId: "t1", label: "thread-t1", merged: true, request: null });
    expect(closed.report?.applied).toBe(true);
    const merged = await memory.recall({ userId: "u1" }, { query: "train", scope: "user" });
    expect(merged.hits.map((h) => h.object)).toEqual(["booked the 9:40 train"]);
    expect(memory.db.forks().find((f) => f.label === "thread-t1")?.state).toBe("merged");
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Threads can write to a branch#Conflicting merge-back]] {level: integration}
  it("merges nothing, records a merge request and names the conflict when the parent moved", async () => {
    const dir = join(tempDir(), "forks");
    const memory = newMemory({ branches: { dir } });
    const user = { userId: "u1" };
    const thread = { userId: "u1", threadId: "t1" };
    const fact = await memory.remember(user, { subject: "alice", predicate: "worksAt", object: { entity: "acme" } });
    // the thread corrects the fact in its branch; then the parent corrects it differently
    await memory.correct(thread, { id: fact.id, object: { entity: "globex" }, reason: "thread says globex" });
    await memory.correct(user, { id: fact.id, object: { entity: "initech" }, reason: "parent says initech" });
    const closed = memory.closeThread("t1");
    expect(closed.merged).toBe(false);
    expect(closed.report?.applied).toBe(false);
    expect(closed.request).not.toBeNull();
    expect(closed.report!.conflictsTotal + closed.report!.reviewReasons.length).toBeGreaterThan(0);
    expect(memory.db.mergeRequests().map((r) => r.label)).toEqual(["thread-t1"]);
    // the parent still holds its own correction only
    const now = await memory.recall(user, { query: "alice" });
    expect(now.hits.map((h) => h.object)).toEqual([{ entity: "initech" }]);
  });

  it("closing a thread that never wrote does nothing", () => {
    const memory = newMemory({ branches: { dir: join(tempDir(), "forks") } });
    expect(memory.closeThread("t9")).toMatchObject({ merged: false, report: null, request: null });
  });
});
