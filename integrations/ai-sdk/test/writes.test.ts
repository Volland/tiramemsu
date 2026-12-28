import { describe, expect, it } from "vitest";
import { stmt } from "@tiramemsu/node";
import { DESCRIPTIONS } from "../src/index.js";
import { CALL, layers, newMemory, statementCount } from "./helpers.js";

const V = "urn:tiramemsu:v:";
const SYS = "urn:tiramemsu:sys:";
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Why statements with predicate `p` were retracted, from the history view. */
function retractionReasons(db: import("@tiramemsu/node").Database, p: string): string[] {
  const r = db.history().sparql(
    `SELECT ?why WHERE { ?s <${p}> ?o ~ ?r . ?r <urn:tiramemsu:tm:txRetracted> ?t . ?t <${SYS}reason> ?why }`,
  );
  if (r.kind !== "select") throw new Error("not a select");
  return r.rows.map((row) => String(row.why));
}

describe("Remember asserts with layers", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Remember asserts with layers#Fact with layers]] {level: integration}
  it("asserts the fact, its confidence and source layers and its membership in one transaction", async () => {
    const memory = newMemory();
    const tools = memory.tools({ userId: "u1" });
    const out = (await tools.remember.execute!(
      { subject: "alice", predicate: "worksAt", object: { entity: "acme" }, confidence: 0.9, source: "user said so" },
      CALL,
    )) as { id: number; new: boolean; t: number };
    expect(out.new).toBe(true);
    const fact = memory.db.now().triples({ s: { iri: "urn:tiramemsu:ai:alice" }, p: { iri: "urn:tiramemsu:ai:worksAt" } });
    expect(fact).toHaveLength(1);
    expect(fact[0]).toMatchObject({ eid: out.id, o: { iri: "urn:tiramemsu:ai:acme" }, tAdd: out.t });
    expect(layers(memory.db, out.id, `${V}confidence`)).toEqual([0.9]);
    expect(layers(memory.db, out.id, `${V}source`)).toEqual(["user said so"]);
    expect(memory.db.now().graphMembers(memory.userGraph("u1"))).toContain(out.id);
    // everything in the same transaction, with the application's author
    const all = memory.db.now().triples({ s: stmt(out.id) });
    expect(new Set(all.map((r) => r.tAdd))).toEqual(new Set([out.t]));
    expect(memory.db.now().triples({ s: { tx: out.t }, p: { iri: `${SYS}author` } }).map((r) => r.o)).toEqual([
      { iri: "urn:tiramemsu:ai:agent/app" },
    ]);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Remember asserts with layers#Note]] {level: integration}
  it("asserts a note about the scope's subject that a text recall finds", async () => {
    const memory = newMemory();
    const { id } = await memory.remember({ userId: "u1" }, { text: "prefers window seats" });
    const row = memory.db.now().triples({ o: "prefers window seats" });
    expect(row.map((r) => [r.eid, r.s, r.p])).toEqual([[id, memory.userGraph("u1"), { iri: `${V}note` }]]);
    const { hits } = await memory.recall({ userId: "u1" }, { query: "window seats" });
    expect(hits.map((h) => [h.id, h.kind, h.object])).toEqual([[id, "note", "prefers window seats"]]);
  });
});

describe("Authority comes from the application", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Authority comes from the application#Model cannot claim an author]] {level: unit}
  it("refuses an author in tool input and writes nothing", async () => {
    const memory = newMemory();
    const before = statementCount(memory.db);
    const out = await memory.tools({ userId: "u1" }).remember.execute!(
      { subject: "alice", predicate: "worksAt", object: "acme", author: "admin" } as never,
      CALL,
    );
    expect(out).toMatchObject({ error: { code: "InvalidArgument" } });
    expect(statementCount(memory.db)).toBe(before);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Authority comes from the application#Out-of-scope id]] {level: integration}
  it("refuses to forget a statement of another user's graph", async () => {
    const memory = newMemory();
    const { id } = await memory.remember({ userId: "u2" }, { text: "u2 secret" });
    const out = await memory.tools({ userId: "u1" }).forget_memory.execute!({ id, reason: "try" }, CALL);
    expect(out).toMatchObject({ error: { code: "NotInScope" } });
    expect(memory.db.now().triples({ o: "u2 secret" }).map((r) => r.eid)).toEqual([id]);
    const fix = await memory.tools({ userId: "u1" }).correct_memory.execute!({ id, object: "x", reason: "try" }, CALL);
    expect(fix).toMatchObject({ error: { code: "NotInScope" } });
  });
});

describe("Remembering again confirms", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Remembering again confirms#Repeated fact]] {level: integration}
  it("confirms the live statement instead of writing a second one", async () => {
    const memory = newMemory();
    const fact = { subject: "alice", predicate: "worksAt", object: { entity: "acme" } };
    const first = await memory.remember({ userId: "u1" }, fact);
    const second = await memory.remember({ userId: "u1" }, fact);
    expect(second).toMatchObject({ id: first.id, new: false });
    expect(memory.db.now().triples({ s: { iri: "urn:tiramemsu:ai:alice" } })).toHaveLength(1);
    expect(layers(memory.db, first.id, `${SYS}confirmedBy`)).toEqual([{ tx: second.t }]);
    expect(layers(memory.db, first.id, `${V}text`)).toEqual(["alice worksAt acme"]);
  });
});

describe("Correct supersedes with a reason", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Correct supersedes with a reason#Correction keeps the old fact]] {level: integration}
  it("returns the corrected fact under a new id and keeps the old one in history", async () => {
    const memory = newMemory();
    const scope = { userId: "u1" };
    const old = await memory.remember(scope, { subject: "alice", predicate: "worksAt", object: { entity: "acme" }, confidence: 0.7 });
    const fixed = (await memory.tools(scope).correct_memory.execute!(
      { id: old.id, object: { entity: "globex" }, reason: "user correction" },
      CALL,
    )) as { id: number; replaces: number };
    expect(fixed.replaces).toBe(old.id);
    expect(fixed.id).not.toBe(old.id);
    const now = await memory.recall(scope, { query: "alice" });
    expect(now.hits.map((h) => [h.id, h.object])).toEqual([[fixed.id, { entity: "globex" }]]);
    expect(now.hits[0].evidence.confidence).toBe(0.7);
    // the new words are the only text layer, and in the scope
    expect(layers(memory.db, fixed.id, `${V}text`)).toEqual(["alice worksAt globex"]);
    expect(memory.db.now().graphMembers(memory.userGraph("u1"))).toContain(fixed.id);
    const before = await memory.recall(scope, { query: "alice", asOf: { tx: old.t } });
    expect(before.hits.map((h) => [h.id, h.object])).toEqual([[old.id, { entity: "acme" }]]);
    expect(retractionReasons(memory.db, "urn:tiramemsu:ai:worksAt")).toEqual(["user correction"]);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Correct supersedes with a reason#Missing reason]] {level: unit}
  it("refuses a correction without a reason and writes nothing", async () => {
    const memory = newMemory();
    const { id } = await memory.remember({ userId: "u1" }, { subject: "alice", predicate: "worksAt", object: "acme" });
    const before = statementCount(memory.db);
    for (const input of [{ id, object: "globex" }, { id, object: "globex", reason: "  " }]) {
      const out = await memory.tools({ userId: "u1" }).correct_memory.execute!(input as never, CALL);
      expect(out).toMatchObject({ error: { code: "InvalidArgument" } });
    }
    expect(statementCount(memory.db)).toBe(before);
  });

  it("refuses to correct a fact another scope also holds", async () => {
    const memory = newMemory();
    const fact = { subject: "alice", predicate: "worksAt", object: { entity: "acme" } };
    const { id } = await memory.remember({ userId: "u1" }, fact);
    await memory.remember({ userId: "u2" }, fact);
    await expect(memory.correct({ userId: "u1" }, { id, object: { entity: "globex" }, reason: "r" })).rejects.toMatchObject({
      code: "SharedMemory",
    });
  });
});

describe("Forget retracts and never deletes", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Forget retracts and never deletes#Forgotten memory leaves now and stays in history]] {level: integration}
  it("leaves now, stays as of before, and history joins it to the reason", async () => {
    const memory = newMemory();
    const scope = { userId: "u1" };
    const { id, t } = await memory.remember(scope, { subject: "alice", predicate: "likes", object: "jazz", confidence: 0.5 });
    await sleep(2);
    const out = (await memory.tools(scope).forget_memory.execute!({ id, reason: "user asked" }, CALL)) as { retracted: boolean };
    expect(out.retracted).toBe(true);
    expect((await memory.recall(scope, { query: "jazz" })).hits).toEqual([]);
    expect((await memory.recall(scope, { query: "jazz", asOf: { tx: t } })).hits.map((h) => h.id)).toEqual([id]);
    expect(retractionReasons(memory.db, "urn:tiramemsu:ai:likes")).toEqual(["user asked"]);
    // the layers went with it, and every row is still there
    expect(layers(memory.db, id, `${V}confidence`)).toEqual([]);
    expect(memory.db.history().triples({ s: stmt(id) }).length).toBeGreaterThan(0);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Forget retracts and never deletes#Tool description is honest]] {level: unit}
  it("says in the tool description that the memory stays in history", () => {
    const memory = newMemory();
    const d = memory.tools({ userId: "u1" }).forget_memory.description ?? "";
    expect(d).toBe(DESCRIPTIONS.forget_memory);
    expect(d).toMatch(/nothing is deleted/);
    expect(d).toMatch(/stays\s+in history/);
    expect(d).toMatch(/as of an earlier time/);
    // no delete anywhere in the surface
    expect(Object.keys(memory.tools({ userId: "u1" }))).toEqual(["recall_memory", "remember", "correct_memory", "forget_memory"]);
    expect("delete" in memory || "erase" in memory).toBe(false);
  });

  it("removes a fact another scope also holds from this scope only", async () => {
    const memory = newMemory();
    const fact = { subject: "alice", predicate: "worksAt", object: { entity: "acme" } };
    const { id } = await memory.remember({ userId: "u1" }, fact);
    await memory.remember({ userId: "u2" }, fact);
    const out = memory.forget({ userId: "u1" }, { id, reason: "not mine" });
    expect(out.retracted).toBe(false);
    expect((await memory.recall({ userId: "u1" }, { query: "acme" })).hits).toEqual([]);
    expect((await memory.recall({ userId: "u2" }, { query: "acme" })).hits.map((h) => h.id)).toEqual([id]);
  });
});
