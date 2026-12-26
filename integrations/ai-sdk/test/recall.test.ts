import { describe, expect, it } from "vitest";
import { stmt } from "@tiramemsu/node";
import { createTiramemsuMemory } from "../src/index.js";
import { CALL, newMemory, statementCount, topicEmbed } from "./helpers.js";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe("Embeddings are supplied by the application", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Embeddings are supplied by the application#Function embedder]] {level: integration}
  it("stores a vector computed by the function and recalls by meaning", async () => {
    const memory = newMemory({ embedding: { embed: topicEmbed, dimensions: 4, iri: "urn:test:topics" } });
    const { id } = await memory.remember({ userId: "u1" }, { text: "drinks an espresso every morning" });
    // the vector is stored under the configured model
    expect(memory.db.now().unembedded({ iri: "urn:test:topics" })).not.toContain(id);
    const { hits, channels } = await memory.recall({ userId: "u1" }, { query: "coffee" });
    expect(channels).toEqual(["text", "vector"]);
    expect(hits.map((h) => h.id)).toEqual([id]);
    // a fact's vector is on its text layer, and the hit is the fact
    const fact = await memory.remember({ userId: "u1" }, { subject: "alice", predicate: "worksAt", object: { entity: "acme" } });
    const job = await memory.recall({ userId: "u1" }, { query: "job" });
    // the vector channel ranks every vector; the nearest comes first
    expect([job.hits[0].id, job.hits[0].kind]).toEqual([fact.id, "fact"]);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Embeddings are supplied by the application#No embedder]] {level: integration}
  it("recalls on the text channel only and says so", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { text: "drinks an espresso every morning" });
    const out = (await memory.tools({ userId: "u1" }).recall_memory.execute!({ query: "espresso" }, CALL)) as {
      channels: string[];
      hits: unknown[];
    };
    expect(out.channels).toEqual(["text"]);
    expect(out.hits).toHaveLength(1);
    expect((await memory.recall({ userId: "u1" }, { query: "coffee" })).hits).toEqual([]);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Embeddings are supplied by the application#Wrong dimension]] {level: integration}
  it("fails remember with InvalidQuery and writes nothing when the vector is too short", async () => {
    const memory = newMemory({ embedding: { embed: async (t) => t.map(() => [1, 0, 0]), dimensions: 4 } });
    const before = statementCount(memory.db);
    const out = await memory.tools({ userId: "u1" }).remember.execute!({ text: "drinks tea" }, CALL);
    expect(out).toMatchObject({ error: { code: "InvalidQuery" } });
    expect(statementCount(memory.db)).toBe(before);
  });

  it("fills the backlog of memories written before the embedder", async () => {
    const plain = newMemory();
    await plain.remember({ userId: "u1" }, { text: "drinks an espresso every morning" });
    await plain.remember({ userId: "u1" }, { subject: "alice", predicate: "worksAt", object: { entity: "acme" } });
    // the same file, now with an embedder
    const again = createTiramemsuMemory({ db: plain.db, embedding: { embed: topicEmbed, dimensions: 4 } });
    expect(await again.embedBacklog()).toBe(2);
    const coffee = await again.recall({ userId: "u1" }, { query: "coffee" });
    expect(coffee.hits[0]).toMatchObject({ kind: "note", object: "drinks an espresso every morning" });
    expect(await again.embedBacklog()).toBe(0);
  });
});

describe("Recall returns ranked memories with evidence", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence#Evidence on a hit]] {level: integration}
  it("carries the statement id, confidence and confirmations", async () => {
    const memory = newMemory();
    const fact = { subject: "alice", predicate: "worksAt", object: { entity: "acme" } };
    const first = await memory.remember({ userId: "u1" }, { ...fact, confidence: 0.8 });
    await memory.remember({ userId: "u1", author: "reviewer" }, fact);
    const { hits } = await memory.recall({ userId: "u1" }, { query: "acme" });
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({
      id: first.id,
      kind: "fact",
      subject: "alice",
      predicate: "worksAt",
      object: { entity: "acme" },
      rank: 1,
      evidence: { confidence: 0.8, confirmations: 1, authors: 2, tAdd: first.t },
    });
    expect(hits[0].score).toBeGreaterThan(0);
    expect(typeof hits[0].evidence.addedAt).toBe("number");
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence#No confidence layer]] {level: integration}
  it("reports confidence null when there is no confidence layer", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { text: "prefers window seats" });
    await memory.remember({ userId: "u1" }, { subject: "bob", predicate: "seat", object: { entity: "window" } });
    const { hits } = await memory.recall({ userId: "u1" }, { query: "window" });
    expect(hits).toHaveLength(2);
    for (const h of hits) expect(h.evidence.confidence).toBeNull();
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence#Past view]] {level: integration}
  it("does not return a fact remembered after the asOf instant", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { text: "likes jazz" });
    await sleep(5);
    const before = new Date();
    await sleep(5);
    await memory.remember({ userId: "u1" }, { text: "likes jazz piano" });
    const past = await memory.recall({ userId: "u1" }, { query: "jazz", asOf: before });
    expect(past.hits.map((h) => h.object)).toEqual(["likes jazz"]);
    const now = await memory.recall({ userId: "u1" }, { query: "jazz" });
    expect(now.hits).toHaveLength(2);
  });

  it("reports valid time", async () => {
    const memory = newMemory();
    await memory.remember({ userId: "u1" }, { subject: "alice", predicate: "worksAt", object: { entity: "acme" }, validFrom: "2024-01-01T00:00:00Z" });
    const { hits } = await memory.recall({ userId: "u1" }, { query: "acme" });
    expect(hits[0]).toMatchObject({ validFrom: "2024-01-01T00:00:00.000Z", validTo: null });
    expect(memory.db.now().triples({ s: stmt(hits[0].id) }).length).toBeGreaterThan(0);
  });
});

describe("Memories are scoped by named graph", () => {
  // @tg: verifies:: [[openspec:ai-sdk-memory#Memories are scoped by named graph#Users do not see each other]] {level: integration}
  it("returns only the scope user's facts", async () => {
    const memory = newMemory();
    const mine = await memory.remember({ userId: "u1" }, { text: "likes green tea" });
    await memory.remember({ userId: "u2" }, { text: "hates tea" });
    const { hits } = await memory.recall({ userId: "u1" }, { query: "tea" });
    expect(hits.map((h) => h.id)).toEqual([mine.id]);
  });

  // @tg: verifies:: [[openspec:ai-sdk-memory#Memories are scoped by named graph#Thread scope widens to the user]] {level: integration}
  it("keeps a thread's memory out of other threads unless the user scope is asked for", async () => {
    const memory = newMemory();
    const { id } = await memory.remember({ userId: "u1", threadId: "t1" }, { text: "tea at noon" });
    expect(memory.db.now().graphMembers(memory.threadGraph("u1", "t1"))).toContain(id);
    expect((await memory.recall({ userId: "u1", threadId: "t2" }, { query: "tea" })).hits).toEqual([]);
    const wide = await memory.recall({ userId: "u1", threadId: "t2" }, { query: "tea", scope: "user" });
    expect(wide.hits.map((h) => h.id)).toEqual([id]);
    expect((await memory.recall({ userId: "u1", threadId: "t1" }, { query: "tea" })).hits.map((h) => h.id)).toEqual([id]);
  });
});
