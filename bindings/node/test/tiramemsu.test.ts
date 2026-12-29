// @tiramemsu/node — integration tests covering all required scenarios.
// Run after `npm run build:native` (the .node file must exist).

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it, expect } from "vitest";
import { Database, iri, Ref, stmt, TiramemsuError, type OnConflict } from "../lib/index.ts";

// Helpers matching the bridge test namespace.
const v = (s: string) => iri(`urn:tiramemsu:v:${s}`);
const alice    = v("alice");
const acme     = v("acme");
const globex   = v("globex");
const worksAt  = v("worksAt");
const confidence = v("confidence");
const knows    = v("knows");

function tempDb(): { db: Database; dir: string } {
  const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
  const db  = Database.open(join(dir, "test.db"));
  return { db, dir };
}

function cleanup(dir: string): void {
  try { rmSync(dir, { recursive: true, force: true }); } catch {}
}

// ---- (a) Alice time-travel story ----------------------------------------

describe("time travel (Alice story)", () => {
  it("covers all four view combinations", () => {
    const { db, dir } = tempDb();
    try {
      // tx1: assert alice worksAt acme valid from 2020-01-01, with a confidence layer
      const r1 = db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme, { validFrom: "2020-01-01" });
        tx.assert(job, confidence, 0.8);
      });
      const jobEid = (r1.results[0] as { eid: number }).eid;

      // tx2: supersede — she left Acme at end of 2023
      db.transact((tx) => { tx.supersede(jobEid, { validTo: "2024-01-01" }); });

      // tx3: she joins Globex on 2024-03-01
      db.transact((tx) => { tx.assert(alice, worksAt, globex, { validFrom: "2024-03-01" }); });

      const orgs = (v: ReturnType<Database["now"]>): string[] => {
        const r = v.sparql(
          "SELECT ?o WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:worksAt> ?o }",
        );
        if (r.kind !== "select") throw new Error("expected select");
        return r.rows.map((row) => JSON.stringify(row["o"])).sort();
      };

      // now: both live statements (no valid-time filter)
      const nowOrgs = orgs(db.now());
      expect(nowOrgs).toContain(JSON.stringify(acme));
      expect(nowOrgs).toContain(JSON.stringify(globex));

      // asOf tx=1: only the original Acme statement existed
      expect(orgs(db.asOf({ tx: 1 }))).toEqual([JSON.stringify(acme)]);

      // asOf tx=1, validAt 2026-01-01: we believed she was still there
      expect(orgs(db.asOf({ tx: 1 }).validAt("2026-01-01"))).toEqual([JSON.stringify(acme)]);

      // now, validAt 2026-01-01: today we know it's Globex
      expect(orgs(db.now().validAt("2026-01-01"))).toEqual([JSON.stringify(globex)]);

      // now, validAt 2024-02-01: gap between jobs — nobody
      expect(orgs(db.now().validAt("2024-02-01"))).toHaveLength(0);

      // history: SPARQL sees a set of (s,p,o), so acme appears once despite two episodes
      expect(orgs(db.history()).length).toBe(2); // acme + globex
    } finally { cleanup(dir); }
  });
});

// ---- (b) Layers via Ref -------------------------------------------------

describe("layers via Ref", () => {
  it("asserts a confidence layer on a statement and reads it back", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme);
        tx.assert(job, confidence, 0.8);  // job is a Ref → resolved to the first eid
      });

      expect(r.asserted.length).toBe(2);

      // Read back via Cypher: relationship graph
      const cr = db.now().cypher("MATCH (a)-[:worksAt]->(c) RETURN a, c");
      expect(cr.columns).toContain("a");
      expect(cr.rows.length).toBe(1);

      // Read back via SPARQL: the confidence triple sits on the statement's eid
      const sr = db.now().sparql(
        "SELECT ?c WHERE { ?s <urn:tiramemsu:v:confidence> ?c }",
      );
      if (sr.kind === "select") {
        expect(sr.rows.length).toBe(1);
        expect(sr.rows[0]["c"]).toBe(0.8);
      } else { expect.fail("expected select"); }
    } finally { cleanup(dir); }
  });
});

// ---- (c) Retract cascade + events --------------------------------------

describe("retract cascade and events", () => {
  it("cascades to layers and records events", () => {
    const { db, dir } = tempDb();
    try {
      const r1 = db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme);
        tx.assert(job, confidence, 0.8);
      });
      const jobEid = (r1.results[0] as { eid: number }).eid;

      const r2 = db.transact((tx) => { tx.retract(jobEid); });

      // Both explicit retract and cascade of the confidence layer
      expect(r2.retracted.length).toBe(2);
      const kinds = r2.retracted.map((x) => x.kind).sort();
      expect(kinds).toContain("explicit");
      expect(kinds).toContain("cascade");

      // Events since tx 1
      const events = db.now().events(1);
      expect(events.length).toBe(2);
      expect(events.every((e) => e.op === "retract")).toBe(true);

      // Nothing left
      expect(db.now().triples()).toHaveLength(0);
    } finally { cleanup(dir); }
  });

  it("retracts a derived belief with its support", () => {
    const { db, dir } = tempDb();
    try {
      const r1 = db.transact((tx) => {
        const e1 = tx.assert(alice, v("ordered"), v("tea"));
        const e2 = tx.assert(alice, v("ordered"), v("tea2"));
        tx.derive(alice, v("prefers"), v("tea"), [e1, e2]);
      });
      const e1 = (r1.results[0] as { eid: number }).eid;
      const belief = (r1.results[2] as { eid: number; new: boolean });
      expect(belief.new).toBe(true);

      const r2 = db.transact((tx) => { tx.retract(e1); });
      const cascaded = r2.retracted.filter((x) => x.kind === "cascade").map((x) => x.eid);
      expect(cascaded).toContain(belief.eid);
      // the other observation stays
      expect(db.now().triples()).toHaveLength(1);
    } finally { cleanup(dir); }
  });
});

// ---- (d) Speculate keeps nothing ----------------------------------------

describe("speculate", () => {
  it("answers queries hypothetically but commits nothing", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.speculate(
        (tx) => { tx.assert(alice, worksAt, acme); },
        [
          { op: "triples" },
          {
            op: "sparql",
            text: "ASK { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:worksAt> <urn:tiramemsu:v:acme> }",
          },
        ],
      );

      // Speculate sees the op's results
      expect((r.results[0] as unknown[]).length).toBe(1);
      const askR = r.results[1] as { kind: string; value: boolean };
      expect(askR.value).toBe(true);

      // Nothing was committed
      expect(db.now().triples()).toHaveLength(0);
      expect(db.now().events()).toHaveLength(0);
    } finally { cleanup(dir); }
  });
});

// ---- (e) dryRun ---------------------------------------------------------

describe("dryRun", () => {
  it("reports without committing", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.transact(
        (tx) => { tx.assert(alice, worksAt, acme); },
        { dryRun: true },
      );

      expect(r.asserted.length).toBe(1);
      expect(db.now().triples()).toHaveLength(0);
    } finally { cleanup(dir); }
  });
});

// ---- (f) Errors carry .code ---------------------------------------------

describe("errors", () => {
  it("TiramemsuError carries a machine-readable code", () => {
    const { db, dir } = tempDb();
    try {
      // Parse error from invalid SPARQL
      expect(() => db.now().sparql("SELECT ?")).toThrow(TiramemsuError);
      let caught: TiramemsuError | undefined;
      try { db.now().sparql("SELECT ?"); } catch (e) { caught = e as TiramemsuError; }
      expect(caught?.code).toBe("Parse");
      expect(caught?.message.length).toBeGreaterThan(0);

      // NotLive: confirming a statement that does not exist
      let caught3: TiramemsuError | undefined;
      try { db.transact((tx) => { tx.confirm(99); }); } catch (e) { caught3 = e as TiramemsuError; }
      expect(caught3).toBeInstanceOf(TiramemsuError);
      expect(caught3?.code).toBe("NotLive");
    } finally { cleanup(dir); }
  });
});

// ---- (g) Big integer round trip ----------------------------------------

describe("big integer", () => {
  it("round-trips an integer beyond 2^53", () => {
    const { db, dir } = tempDb();
    try {
      const big = BigInt("9007199254740993"); // 2^53 + 1
      db.transact((tx) => { tx.assert(v("x"), v("big"), big); });

      const rows = db.now().triples({ s: v("x") });
      expect(rows.length).toBe(1);
      expect(rows[0].o).toBe(big);
      expect(typeof rows[0].o).toBe("bigint");
    } finally { cleanup(dir); }
  });
});

// ---- (h) Paths ----------------------------------------------------------

describe("paths", () => {
  it("reaches through a two-hop chain", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        tx.assert(v("a"), knows, v("b"));
        tx.assert(v("b"), knows, v("c"));
      });

      // v:knows uses the v: CURIE prefix (= urn:tiramemsu:v:)
      const rows = db.now().path(v("a"), "v:knows+");
      expect(rows.length).toBe(2); // reaches v:b and v:c

      // anyShortest mode returns hop details
      const shortest = db.now().path(v("a"), "v:knows+", { mode: "anyShortest" });
      expect(shortest.length).toBeGreaterThan(0);
      expect(shortest[0].path).not.toBeNull();
    } finally { cleanup(dir); }
  });
});

// ---- (i) Named graphs ---------------------------------------------------

describe("named graphs", () => {
  it("tags statements and queries graph membership", () => {
    const { db, dir } = tempDb();
    try {
      const session = v("session12");

      db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme);
        tx.addToGraph(job, session);
      });

      const graphs = db.now().graphs();
      expect(graphs.some((g) => JSON.stringify(g) === JSON.stringify(session))).toBe(true);

      const members = db.now().graphMembers(session);
      expect(members.length).toBe(1);
    } finally { cleanup(dir); }
  });
});

// ---- (j) Persistence across reopening ----------------------------------

describe("persistence", () => {
  it("data survives opening a second connection to the same file", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-persist-"));
    const path = join(dir, "persist.db");
    try {
      // Write with db1
      const db1 = Database.open(path);
      db1.transact((tx) => { tx.assert(alice, worksAt, acme); });

      // Read with db2 (separate connection to the same file)
      const db2 = Database.open(path);
      const rows = db2.now().triples();
      expect(rows.length).toBe(1);
      expect(JSON.stringify(rows[0].s)).toBe(JSON.stringify(alice));
      expect(JSON.stringify(rows[0].p)).toBe(JSON.stringify(worksAt));
      expect(JSON.stringify(rows[0].o)).toBe(JSON.stringify(acme));
    } finally { cleanup(dir); }
  });
});

// ---- Spec scenarios the first pass left out ------------------------------

describe("annotations, dates and immutable views", () => {
  it("reads a layer with SPARQL {| |} annotation syntax", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme);
        tx.assert(job, confidence, 0.8);
      });
      const r = db.now().sparql(
        "SELECT ?c WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:worksAt> <urn:tiramemsu:v:acme> " +
          "{| <urn:tiramemsu:v:confidence> ?c |} }",
      );
      if (r.kind !== "select") throw new Error("expected select");
      expect(r.rows.map((row) => row["c"])).toEqual([0.8]);
    } finally { cleanup(dir); }
  });

  it("round-trips a Date as an xsd:dateTime", () => {
    const { db, dir } = tempDb();
    try {
      const when = new Date("2026-09-30T12:34:56.000Z");
      db.transact((tx) => { tx.assert(v("x"), v("seenAt"), when); });
      const rows = db.now().triples({ s: v("x") });
      expect(rows.length).toBe(1);
      expect(rows[0].o).toBeInstanceOf(Date);
      expect((rows[0].o as Date).getTime()).toBe(when.getTime());
    } finally { cleanup(dir); }
  });

  it("validAt returns a new view and leaves the original unfiltered", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        tx.assert(alice, worksAt, acme, { validFrom: "2020-01-01", validTo: "2021-01-01" });
      });
      const plain = db.now();
      const filtered = plain.validAt("2026-01-01");
      expect(plain.triples({ s: alice }).length).toBe(1);
      expect(filtered.triples({ s: alice }).length).toBe(0);
      // the original still sees the statement after the filtered view was made
      expect(plain.triples({ s: alice }).length).toBe(1);
    } finally { cleanup(dir); }
  });
});

// ---- Features added after 0.1.0 -------------------------------------------

describe("paths: graphs and time-respecting", () => {
  it("stays inside the listed graphs", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        const ab = tx.assert(v("a"), knows, v("b"));
        tx.assert(v("b"), knows, v("c"));
        tx.addToGraph(ab, v("session12"));
      });
      const ends = (graphs?: ReturnType<typeof v>[]) =>
        db.now().path(v("a"), "v:knows+", { graphs }).map((r) => JSON.stringify(r.end));
      expect(ends([v("session12")])).toEqual([JSON.stringify(v("b"))]);
      expect(ends()).toHaveLength(2);
      expect(ends([v("nowhere")])).toEqual([]);
    } finally { cleanup(dir); }
  });

  it("reports the earliest arrival", () => {
    const { db, dir } = tempDb();
    try {
      const met = v("met");
      db.transact((tx) => {
        tx.assert(v("a"), met, v("b"), { validFrom: 1, validTo: 5 });
        tx.assert(v("b"), met, v("c"), { validFrom: 3, validTo: 9 });
      });
      const arrivals = (timeRespecting?: boolean | { after?: number }) =>
        db.now().path(v("a"), "v:met+", { timeRespecting }).map((r) => r.arrival);
      expect(arrivals(true)).toEqual([1, 3]);
      expect(arrivals({ after: 2 })).toEqual([2, 3]);
      expect(arrivals({ after: 6 })).toEqual([]);
      expect(arrivals()).toEqual([null, null]);
    } finally { cleanup(dir); }
  });

  it("runs temporal path syntax and reports completeness", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    const db = Database.open(join(dir, "test.db"), { pathMaxHops: 2 });
    try {
      const met = v("met");
      db.transact((tx) => {
        tx.assert(v("a"), met, v("b"), { validFrom: 1, validTo: 5 });
        tx.assert(v("b"), met, v("c"), { validFrom: 3, validTo: 9 });
        tx.assert(v("c"), met, v("d"), { validFrom: 4, validTo: 9 });
      });
      const api = db.now().path(v("a"), "v:met+", { timeRespecting: { after: 2 } }).map((r) => r.arrival);
      expect(api).toEqual([2, 3, 4]);
      // SPARQL with a start parameter
      const s = db.now().sparql(
        "SELECT ?t WHERE { SERVICE <urn:tiramemsu:tm:timeRespecting/$start> " +
          "{ v:a v:met+ ?y . ?y tm:arrival ?t } } ORDER BY ?t",
        { params: { start: 2 }, pathCompleteness: true },
      );
      if (s.kind !== "select") throw new Error("expected select");
      expect(s.rows.map((r) => r.t)).toEqual([2, 3, 4]);
      expect(s.pathCompleteness).toEqual({ kind: "exhaustive", maxHops: null, complete: true });
      // Cypher with a start parameter, capped at pathMaxHops = 2
      const c = db.now().cypher(
        "MATCH TIME RESPECTING AFTER $start ARRIVAL AS t (x {`@id`: 'v:a'})-[:met*]->(y) RETURN t ORDER BY t",
        { start: 2 },
        { pathCompleteness: true },
      );
      expect(c.rows).toEqual([[2], [3]]);
      expect(c.pathCompleteness).toEqual({ kind: "cap", maxHops: 2, complete: false });
      expect(db.now().cypher("MATCH (x) RETURN count(x) AS n").pathCompleteness).toBeUndefined();
      // the path report
      const capped = db.now().pathReport(v("a"), "v:met+", { mode: "trail", capped: true });
      expect(capped.rows).toHaveLength(2);
      expect(capped.completeness).toEqual({ kind: "cap", maxHops: 2, complete: false });
      const bound = db.now().pathReport(v("a"), "v:met+", { maxHops: 1 });
      expect(bound.completeness).toEqual({ kind: "bound", maxHops: 1, complete: true });
      expect(db.now().pathReport(v("a"), "v:met+").completeness.kind).toBe("exhaustive");
    } finally { cleanup(dir); }
  });
});

describe("provenance, dependents and bundles", () => {
  it("lists the statements behind each SPARQL row", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(v("a"), v("p"), v("b")); });
      const r = db.now().sparql("SELECT ?o WHERE { v:a v:p ?o }", { provenance: true });
      if (r.kind !== "select") throw new Error("expected select");
      expect(r.provenance).toEqual([[stmt(1)]]);
      expect(r.provenanceGaps).toEqual([]);
      const plain = db.now().sparql("SELECT ?o WHERE { v:a v:p ?o }");
      expect(plain.kind === "select" && plain.provenance).toBeFalsy();
      const path = db.now().sparql("SELECT ?o WHERE { v:a v:p+ ?o }", { provenance: true });
      expect(path.kind === "select" && path.provenanceGaps).toEqual(["recursivePath"]);
      try {
        db.now().sparql("INSERT DATA { v:x v:y v:z }", { queryOnly: true });
        throw new Error("expected a refusal");
      } catch (e) {
        expect(e).toBeInstanceOf(TiramemsuError);
        expect((e as TiramemsuError).code).toBe("Unsupported");
      }
    } finally { cleanup(dir); }
  });

  it("previews what a retraction would cascade to", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme);
        tx.assert(job, v("source"), "chat-1");
      });
      const job = r.asserted[0];
      expect(db.now().dependents(job)).toEqual(r.asserted);
      db.transact((tx) => { tx.retract(job); });
      expect(db.now().dependents(job)).toEqual([]);
      expect(db.asOf({ tx: 1 }).dependents(stmt(job))).toEqual(r.asserted);
    } finally { cleanup(dir); }
  });

  it("moves a belief with its layers and graphs to another database", () => {
    const a = tempDb();
    const b = tempDb();
    try {
      const r = a.db.transact((tx) => {
        const job = tx.assert(alice, worksAt, acme, { validFrom: "2020-01-01" });
        tx.assert(job, confidence, 0.8);
        tx.addToGraph(job, v("session12"));
      });
      const bundle = a.db.now().bundle(r.asserted[0]);
      expect(bundle.format).toBe("tiramemsu-bundle/1");
      const t = b.db.transact((tx) => {
        const fact = tx.importBundle(bundle);
        tx.assert(fact, v("importedFrom"), v("agentA"));
      });
      const imported = t.results[0] as { root: number; statements: Array<{ new: boolean }> };
      expect(imported.statements).toHaveLength(3);
      expect(imported.statements.every((s) => s.new)).toBe(true);
      expect(b.db.now().graphMembers(v("session12"))).toEqual([imported.root]);
    } finally { cleanup(a.dir); cleanup(b.dir); }
  });

  it("uses a statement as a graph name", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.transact((tx) => {
        const edge = tx.assert(alice, knows, v("bob"));
        const fact = tx.assert(v("bob"), worksAt, acme);
        tx.addToGraph(fact, edge);
      });
      const [edge, fact] = r.asserted;
      expect(db.now().graphMembers(stmt(edge))).toEqual([fact]);
    } finally { cleanup(dir); }
  });
});

// ---- query budgets -------------------------------------------------------

describe("query budgets", () => {
  const code = (f: () => unknown): string | undefined => {
    try { f(); } catch (e) { return (e as TiramemsuError).code; }
    return undefined;
  };

  it("bounds reads and writes with typed error codes", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        for (let i = 0; i < 1500; i++) tx.assert(v(`n${i}`), v("p"), i);
      });
      const cross = "SELECT (COUNT(*) AS ?c) WHERE { ?a v:p ?x . ?b v:p ?y . ?c2 v:p ?z }";
      expect(code(() => db.now().withBudget({ timeoutMs: 100 }).sparql(cross))).toBe("DeadlineExceeded");
      const capped = db.now().withBudget({ maxRows: 10 });
      expect(code(() => capped.triples())).toBe("ResultLimitExceeded");
      expect(code(() => capped.sparql("SELECT ?s WHERE { ?s v:p ?o }"))).toBe("ResultLimitExceeded");
      // a fitting budget changes nothing, and the view keeps its time selection
      expect(capped.triples({ s: v("n1") })).toHaveLength(1);
      expect(db.asOf({ tx: 0 }).withBudget({ maxRows: 1 }).triples()).toEqual([]);
      // a stopped write commits nothing
      const before = db.now().triples({ p: v("q") }).length;
      expect(code(() => db.cypherWrite(
        "MATCH (a), (b), (c) WHERE a.p >= 0 AND b.p >= 0 AND c.p >= 0 CREATE (a)-[:q]->(b)",
        undefined,
        { budget: { timeoutMs: 100 } },
      ))).toBe("DeadlineExceeded");
      expect(db.cancel("pre")).toBe(false);
      expect(code(() => db.transact((tx) => { tx.assert(v("x"), v("q"), v("y")); },
        { budget: { cancelKey: "pre" } }))).toBe("Cancelled");
      expect(db.now().triples({ p: v("q") })).toHaveLength(before);
      // budget and transaction options travel together
      const r = db.transact((tx) => { tx.assert(v("x"), v("q"), v("y")); },
        { dryRun: true, budget: { timeoutMs: 10000 } });
      expect(r.asserted).toHaveLength(1);
      expect(db.now().triples({ p: v("q") })).toHaveLength(before);
    } finally { cleanup(dir); }
  });

  it("opens with a reader timeout", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    try {
      const db = Database.open(join(dir, "r.db"), { readers: 1, readerTimeoutMs: 50 });
      expect(db.now().triples()).toEqual([]);
      expect(db.info().readers).toBe(1);
    } finally { cleanup(dir); }
  });

  it("opens with SQLite memory options", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    try {
      const db = Database.open(join(dir, "m.db"), { sqliteCacheSize: 2 ** 20, sqliteMmapSize: 2 ** 30 });
      expect(db.now().triples()).toEqual([]);
      expect(() => Database.open(join(dir, "m.db"), { sqliteMmapSize: -1 })).toThrow(/sqliteMmapSize/);
    } finally { cleanup(dir); }
  });
});

describe("bulk import", () => {
  const code = (f: () => unknown): string | undefined => {
    try { f(); return undefined; } catch (e) { return (e as TiramemsuError).code; }
  };

  it("commits chunks, refuses other writes and analyses once on finish", () => {
    const { db, dir } = tempDb();
    try {
      const imp = db.bulkImport();
      try {
        const r = imp.chunk((tx) => { for (let i = 0; i < 5; i++) tx.assert(v(`a${i}`), v("p"), i); });
        expect(r.t).toBe(1);
        expect(r.progress.chunks).toBe(1);
        imp.chunk([{ op: "assert", s: v("b"), p: v("p"), o: 1 }]);
        expect(code(() => imp.chunk((tx) => { tx.confirm(99); }))).toBe("NotLive");
        expect(code(() => db.transact((tx) => { tx.assert(v("x"), v("p"), 1); }))).toBe("ImportInProgress");
        expect(code(() => db.bulkImport())).toBe("ImportInProgress");
        expect(db.info().importActive).toBe(true);
        expect(db.now().triples()).toHaveLength(6);
        const p = imp.progress();
        expect([p.chunks, p.rejected, p.asserted]).toEqual([2, 1, 6]);
      } finally {
        const s = imp.finish();
        expect(s.analyzed).toBe(true);
        expect(s.maintenanceError).toBeNull();
        expect(s.progress.txs).toEqual([1, 2]);
      }
      expect(db.info().importActive).toBe(false);
      db.transact((tx) => { tx.assert(v("x"), v("p"), 1); });

      const second = db.bulkImport();
      second.chunk((tx) => { tx.assert(v("c"), v("p"), 1); });
      expect(second.cancel().chunks).toBe(1);
      expect(db.info().statisticsDue).toBe(true);
      expect(db.now().triples()).toHaveLength(8);
    } finally { cleanup(dir); }
  });
});

// ---- text recall ------------------------------------------------------------

describe("text recall", () => {
  it("recalls ranked statements with evidence from the API, SPARQL and Cypher", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    try {
      const db = Database.open(join(dir, "t.db"), { textIndex: true });
      const r = db.transact((tx) => {
        const n = tx.assert(alice, v("note"), "met at the lisbon offsite");
        tx.assert(n, confidence, 0.9);
        tx.assert(v("bob"), v("note"), "lisbon");
      });
      const hits = db.now().textSearch("lisbon");
      expect(hits).toHaveLength(2);
      const a = hits.find((h) => h.eid === r.asserted[0])!;
      expect(a.text).toBe("met at the lisbon offsite");
      expect(a.s).toEqual(alice);
      expect(a.evidence.confidence).toBe(0.9);
      const b = hits.find((h) => h.eid === r.asserted[2])!;
      expect(b.evidence.confidence).toBeNull();
      expect(hits.map((h) => h.rank)).toEqual([1, 2]);
      expect(db.now().textSearch("offsite nowhere", { mode: "any", limit: 1 })).toHaveLength(1);
      expect(db.now().textSearch("lisbon", { graphs: [v("nowhere")] })).toEqual([]);
      const s = db.now().sparql('SELECT ?e WHERE { ?e tm:textMatch "lisbon" ; tm:textRank ?r } ORDER BY ?r');
      expect((s as { rows: unknown[] }).rows).toHaveLength(2);
      const c = db.now().cypher("CALL tiramemsu.text.search('lisbon') YIELD rank RETURN rank");
      expect(c.rows).toEqual([[1], [2]]);
      expect(db.rebuildTextIndex()).toBe(2);
      expect(db.enableTextIndex()).toBe(false);
      expect(db.now().textSearch("lisbon").map((h) => h.eid)).toEqual(hits.map((h) => h.eid));
    } finally { cleanup(dir); }
  });

  it("reports a missing index with a typed code", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(alice, v("note"), "not indexed yet"); });
      let code: string | undefined;
      try { db.now().textSearch("indexed"); } catch (e) { code = (e as TiramemsuError).code; }
      expect(code).toBe("TextIndexUnavailable");
      expect(db.enableTextIndex()).toBe(true);
      expect(db.now().textSearch("indexed")).toHaveLength(1);
    } finally { cleanup(dir); }
  });
});

// ---- saved answers ---------------------------------------------------------

describe("saved answers", () => {
  it("marks a saved answer stale when its support is retracted, and refreshes it", () => {
    const { db, dir } = tempDb();
    try {
      const r = db.transact((tx) => { tx.assert(alice, worksAt, acme); });
      const a = db.saveAnswer("employer", { text: "SELECT ?o WHERE { v:alice v:worksAt ?o }" });
      expect(a.status).toBe("fresh");
      expect(a.dependencies).toEqual([r.asserted[0]]);
      expect(a.coverage).toEqual(["mutableView"]);
      expect(a.result).toMatchObject({ kind: "select", rows: [{ o: acme }] });
      // a parameterized Cypher answer on a fixed view keeps both
      const c = db.saveAnswer("count", {
        language: "cypher",
        text: "MATCH (p)-[:worksAt]->(c) WHERE $min >= 0 RETURN count(*) AS n",
        params: { min: 1 },
        view: db.asOf({ tx: 1 }),
      });
      expect(c.params).toEqual({ min: 1 });
      expect(c.view).toEqual({ kind: "asOf", tx: 1 });
      // a new matching row: recheck; then the retraction: stale
      db.transact((tx) => { tx.assert(alice, worksAt, globex); });
      const first = db.checkSavedAnswers();
      expect(first.map((m) => [m.name, m.status, m.cause])).toEqual([["employer", "recheck", "insertion"]]);
      db.transact((tx) => { tx.retract(r.asserted[0]); });
      const second = db.checkSavedAnswers();
      expect(second).toHaveLength(1);
      expect(second[0].status).toBe("stale");
      expect(second[0].cause).toBe("supportRetracted");
      expect(second[0].event).toMatchObject({ eid: r.asserted[0], op: "retract", kind: "explicit" });
      expect(db.checkSavedAnswers()).toEqual([]);
      // a failed refresh keeps the mark
      db.cancel("refresh-1");
      let code: string | undefined;
      try { db.refreshAnswer("employer", { cancelKey: "refresh-1" }); } catch (e) { code = (e as TiramemsuError).code; }
      expect(code).toBe("Cancelled");
      expect(db.savedAnswer("employer")!.status).toBe("stale");
      expect(db.savedAnswer("employer")!.checkpoint).toBe(1);
      const fresh = db.refreshAnswer("employer");
      expect(fresh.status).toBe("fresh");
      expect(fresh.revision).toBe(2);
      expect(fresh.result).toMatchObject({ rows: [{ o: globex }] });
      expect(db.savedAnswers().map((s) => s.name)).toEqual(["count", "employer"]);
      expect(db.deleteSavedAnswer("count")).toBe(true);
      expect(db.savedAnswer("count")).toBeNull();
      try { db.refreshAnswer("count"); } catch (e) { code = (e as TiramemsuError).code; }
      expect(code).toBe("SavedAnswerNotFound");
    } finally { cleanup(dir); }
  });
});

// ---- native cyclic joins --------------------------------------------------------

describe("native cyclic joins", () => {
  // @tg: verifies:: [[tests#Cyclic Joins#Bindings Expose LFTJ Routing]] {since: "2026-10-03", level: unit}
  it("opts in with lftj, explains the route and returns the SQL rows", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    try {
      const path = join(dir, "t.db");
      const tri = "SELECT ?x ?y ?z WHERE { ?x v:k ?y . ?y v:k ?z . ?z v:k ?x }";
      const plain = Database.open(path);
      plain.now().sparql("INSERT DATA { v:a v:k v:b . v:b v:k v:c . v:c v:k v:a . v:a v:k v:c }");
      const base = plain.now().explainSparql(tri);
      expect(base.regions.some((r) => r.note === "cyclicLftjDisabled")).toBe(true);
      const rows = (db: Database) =>
        ((db.now().sparql(tri) as { rows: unknown[] }).rows.map((r) => JSON.stringify(r))).sort();
      const want = rows(plain);
      expect(want).toHaveLength(3);
      const native = Database.open(path, { lftj: true, lftjMinRows: 0 });
      const ex = native.now().explainSparql(tri);
      const region = ex.regions.find((r) => r.kind === "nativeLftj");
      expect(region?.note).toBe("lftjNative");
      expect(ex.sql).toContain("tm_lftj(");
      expect(rows(native)).toEqual(want);
    } finally { cleanup(dir); }
  });
});

// ---- memory conflict review -----------------------------------------------------

describe("memory conflict review", () => {
  // @tg: verifies:: [[tests#Memory Conflict Review#Node Exposes Conflict Review]] {since: "2026-10-03", level: unit}
  it("lists conflicts with evidence and previews a bundle without committing", () => {
    const a = tempDb();
    const b = tempDb();
    try {
      const sys = (s: string) => iri(`urn:tiramemsu:sys:${s}`);
      a.db.transact((tx) => {
        tx.meta(sys("author"), v("agent7"));
        const job = tx.assert(alice, worksAt, acme, { validFrom: 0 });
        tx.assert(job, confidence, 0.8);
        tx.assert(alice, worksAt, globex, { validFrom: 10, validTo: 20 });
      });
      const events = a.db.now().events(0);
      const cs = a.db.now().conflicts();
      expect(cs).toHaveLength(1);
      expect(cs[0].s).toEqual(alice);
      expect(cs[0].overlaps).toEqual([{ validFrom: 10, validTo: 20 }]);
      expect(cs[0].values.map((x) => x.o)).toEqual([acme, globex]);
      const e = cs[0].values[0].statements[0];
      expect(e.confidence).toBe(0.8);
      expect(e.authors).toEqual([v("agent7")]);
      expect(cs[0].values[1].statements[0].confidence).toBeNull();
      expect(a.db.now().conflicts({ s: v("bob") })).toEqual([]);
      expect(a.db.now().conflicts({ p: worksAt, limit: 1 })).toHaveLength(1);
      expect(a.db.now().events(0)).toEqual(events);

      const r = b.db.transact((tx) => { const x = tx.assert(v("bob"), worksAt, acme); tx.assert(x, confidence, 0.4); });
      const bundle = b.db.now().bundle(r.asserted[0]);
      const p = a.db.previewBundle(bundle, { timeoutMs: 5000 });
      expect(p.wouldCommit).toBe(true);
      expect(p.failure).toBeNull();
      expect(p.statements!.every((s) => s.new)).toBe(true);
      expect(p.burned.statements).toEqual(p.report!.asserted);
      expect(p.scope.reserved).toBe(false);
      expect(a.db.now().events(0)).toEqual(events);
      const applied = a.db.transact((tx) => { tx.importBundle(bundle); });
      expect(applied.asserted).toHaveLength(2);
    } finally { cleanup(a.dir); cleanup(b.dir); }
  });
});

// ---- new node references -------------------------------------------------

describe("newNode", () => {
  it("returns a Ref that resolves in later ops of the same transaction", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        const n = tx.newNode();
        tx.assert(n, v("name"), "Ada");
        tx.assert(alice, knows, n);
      });
      const r = db.now().sparql(
        'SELECT ?x WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:knows> ?x . ?x <urn:tiramemsu:v:name> "Ada" }',
      );
      if (r.kind !== "select") throw new Error("expected select");
      expect(r.rows.length).toBe(1);
    } finally {
      cleanup(dir);
    }
  });
});

// ---- vector recall -------------------------------------------------------

describe("vector recall", () => {
  // @tg: verifies:: [[tests#Vector Recall#Node Stores And Searches Vectors]] {since: "2026-10-03", level: unit}
  it("stores embeddings, searches exactly and fuses with text", () => {
    const dir = mkdtempSync(join(tmpdir(), "tiramemsu-test-"));
    try {
      const db = Database.open(join(dir, "v.db"), { textIndex: true });
      const model = "urn:example:models:toy";
      db.transact((tx) => {
        tx.defineEmbeddingModel(model, 2);
        const a = tx.assert(v("trip"), v("note"), "lisbon offsite");
        tx.setEmbedding(a, model, [1, 0]);
        const b = tx.assert(v("trip"), v("note"), "tram tickets");
        tx.setEmbedding(b, model, [0, 1]);
      });
      const r = db.now().vectorSearch(model, [0.9, 0.1], { limit: 1 });
      expect(r.exact).toBe(true);
      expect(r.candidates).toBe(2);
      expect(r.hits[0].o).toBe("lisbon offsite");
      const fused = db.now().recall({ text: "tram", model, vector: [1, 0], limit: 5 });
      expect(fused.map((h) => h.o).sort()).toEqual(["lisbon offsite", "tram tickets"]);
      expect(db.now().unembedded(model).length).toBeGreaterThan(0);
      expect(() =>
        db.transact((tx) => { tx.setEmbedding(r.hits[0].eid, model, [0, 1]); }),
      ).toThrowError(/EmbeddingConflict|different embedding/);
      db.transact((tx) => { tx.dropEmbeddingModel(model); });
      expect(() => db.now().vectorSearch(model, [0.9, 0.1], { limit: 1 }))
        .toThrowError(/InvalidQuery|not a defined/);
      db.transact((tx) => { tx.defineEmbeddingModel(model, 2); });
      expect(db.now().vectorSearch(model, [0.9, 0.1], { limit: 1 }).hits[0].o)
        .toBe("lisbon offsite");
    } finally {
      cleanup(dir);
    }
  });
});

// ---- N3 reasoning ----------------------------------------------------------

describe("N3 reasoning", () => {
  const rdfType = iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
  const socrates = "{ ?x a v:Human } => { ?x a v:Mortal } .";

  // @tg: verifies:: [[openspec:n3-reasoning#Reasoning surfaces]] {since: "2026-10-28", level: integration}
  it("reasons with rule text and with a stored rule set", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(v("socrates"), rdfType, v("Human")); });
      const r = db.reason({ rules: socrates });
      expect(r.conclusions).toHaveLength(1);
      expect(r.conclusions[0].o).toEqual(v("Mortal"));
      expect(r.conclusions[0].proof).toEqual({ ruleSet: null, rule: 0, premises: [{ eid: 1 }] });
      expect(r.status).toBe("complete");
      expect(r.pruned).toBe(true);
      // reasoning writes nothing
      expect(db.now().triples()).toHaveLength(1);

      const stored = db.transact((tx) => { tx.storeRules("urn:tiramemsu:v:mortality", socrates); });
      const rs = (stored.results[0] as { eid: number }).eid;
      const again = db.now().reason({ ruleSet: v("mortality"), time: "atemporal" });
      expect(again.ruleSetStatement).toBe(rs);
      expect(again.conclusions[0].proof.ruleSet).toEqual(v("mortality"));
      const info = db.ruleSetInfo("urn:tiramemsu:v:mortality");
      expect(info.text).toBe(socrates);
      expect(info.monotonicity).toEqual({ kind: "monotonic" });

      expect(() => db.reason({ rules: "{ ?x a" })).toThrowError(/N3 parse error/);
      try {
        db.reason({ ruleSet: "urn:tiramemsu:v:none" });
        throw new Error("expected UnknownRuleSet");
      } catch (e) {
        expect((e as TiramemsuError).code).toBe("UnknownRuleSet");
      }
      const none = db.now().reason({ rules: socrates, scope: { graphs: [v("g")] }, window: { from: "2020-01-01" } });
      expect(none.conclusions).toHaveLength(0);
    } finally { cleanup(dir); }
  });

  it("materializes a rule set, with a dry run first", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        tx.assert(v("socrates"), rdfType, v("Human"));
        tx.storeRules("urn:tiramemsu:v:mortality", socrates);
      });
      const before = db.now().triples().length;
      const dry = db.materialize("urn:tiramemsu:v:mortality", { dryRun: true });
      expect(dry.dryRun).toBe(true);
      expect(dry.derived).toHaveLength(1);
      expect(db.now().triples()).toHaveLength(before);
      const r = db.materialize("urn:tiramemsu:v:mortality", { requireComplete: true });
      expect(r.derived).toHaveLength(1);
      expect(r.status).toBe("complete");
    } finally { cleanup(dir); }
  });
});

// ---- Datalog -----------------------------------------------------------------

describe("Datalog", () => {
  const manager = v("manager");
  const reports = "reports(X, Y) :- v:manager(X, Y).\nreports(X, Z) :- reports(X, Y), v:manager(Y, Z).\n";

  // @tg: verifies:: [[openspec:datalog-programs#Datalog read surfaces#Bridge goal query]] {since: "2026-10-28", level: integration}
  it("answers a goal over program text and a stored program", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => {
        tx.assert(alice, manager, v("bob"));
        tx.assert(v("bob"), manager, v("carol"));
      });
      const r = db.datalog({ program: reports, goal: "reports(v:alice, X)" });
      expect(r.status).toBe("complete");
      expect(r.columns).toEqual(["X"]);
      expect(r.rows.map((row) => row.values)).toEqual([[v("bob")], [v("carol")]]);
      expect(r.rows[0].valid).toEqual([{ from: null, to: null }]);
      expect(r.program).toBeNull();
      // a Datalog run writes nothing
      expect(db.now().triples()).toHaveLength(2);

      const stored = db.transact((tx) => { tx.storeProgram("urn:tiramemsu:v:reporting", reports); });
      const ps = (stored.results[0] as { eid: number }).eid;
      const again = db.now().datalog({ stored: v("reporting"), goal: "reports(v:alice, X)", proof: true });
      expect(again.programStatement).toBe(ps);
      expect(again.program).toEqual(v("reporting"));
      expect(again.rows).toHaveLength(2);
      expect(again.rows[0].proof).toHaveLength(1);
      const info = db.programInfo({ stored: "urn:tiramemsu:v:reporting" });
      expect(info.text).toBe(reports);
      expect(info.rules).toBe(2);
      expect(info.strata).toEqual([{ relations: ["reports"], recursive: true, monotonic: true }]);

      const above = db.datalogReason({ program: `${reports}v:above(X, Y) :- reports(Y, X).\n` });
      expect(above.conclusions.map((c) => [c.s, c.o])).toContainEqual([v("carol"), alice]);
      expect(above.conclusions.every((c) => (c.p as { iri: string }).iri === "urn:tiramemsu:v:above")).toBe(true);
      const e = db.explainDatalog({ program: reports, goal: "reports(v:alice, X)" });
      expect(e.plan.some((l) => l.startsWith("access"))).toBe(true);
      expect(e.result.rows).toHaveLength(2);

      try {
        db.datalog({ program: "p(X) :- v:q(X, Y" });
        throw new Error("expected DatalogParse");
      } catch (err) {
        expect((err as TiramemsuError).code).toBe("DatalogParse");
      }
      try {
        db.datalog({ stored: "urn:tiramemsu:v:none", goal: "reports(v:alice, X)" });
        throw new Error("expected UnknownProgram");
      } catch (err) {
        expect((err as TiramemsuError).code).toBe("UnknownProgram");
      }
      const none = db.now().datalog({ program: reports, goal: "reports(v:alice, X)", scope: { graphs: [v("g")] } });
      expect(none.rows).toHaveLength(0);
    } finally { cleanup(dir); }
  });

  it("materializes a stored Datalog program as derived beliefs", () => {
    const { db, dir } = tempDb();
    try {
      const manager = v("manager");
      db.transact((tx) => {
        tx.assert(v("alice"), manager, v("bob"));
        tx.assert(v("bob"), manager, v("carol"));
        tx.storeProgram(
          "urn:tiramemsu:v:reporting",
          "v:reportsTo(X, Y) :- v:manager(X, Y).\nv:reportsTo(X, Z) :- v:reportsTo(X, Y), v:manager(Y, Z).\n",
        );
      });
      const reportsTo = () =>
        db.now().triples().filter((t) => (t.p as { iri: string }).iri === "urn:tiramemsu:v:reportsTo");
      const before = db.now().triples().length;
      const dry = db.materializeProgram("urn:tiramemsu:v:reporting", { dryRun: true });
      expect(dry.dryRun).toBe(true);
      expect(dry.derived).toHaveLength(3);
      expect(dry.program).toEqual(v("reporting"));
      expect(db.now().triples()).toHaveLength(before);
      expect(reportsTo()).toHaveLength(0);

      const real = db.materializeProgram(v("reporting"), { requireComplete: true });
      expect(real.derived).toHaveLength(3);
      expect(real.status).toBe("complete");
      expect(real.report).not.toBeNull();
            expect(reportsTo()).toHaveLength(3);

      const again = db.materializeProgram("urn:tiramemsu:v:reporting");
      expect(again.derived).toHaveLength(0);
      expect(again.existing).toHaveLength(3);

      try {
        db.materializeProgram("urn:tiramemsu:v:none");
        throw new Error("expected UnknownProgram");
      } catch (err) {
        expect((err as TiramemsuError).code).toBe("UnknownProgram");
      }
    } finally { cleanup(dir); }
  });

  it("checks constraints and reports violations", () => {
    const { db, dir } = tempDb();
    try {
      const role = v("role");
      const ceo = v("CEO");
      db.transact((tx) => { tx.assert(v("a"), role, ceo, { validFrom: "2020-01-01" }); });
      db.transact((tx) => { tx.assert(v("b"), role, ceo, { validFrom: "2023-01-01" }); });
      const policies = "constraint one_ceo error :- v:role(X, v:CEO), v:role(Y, v:CEO), X != Y.\n";
      db.transact((tx) => { tx.storeProgram("urn:tiramemsu:v:policies", policies); });
      const c = db.check({ stored: "urn:tiramemsu:v:policies" });
      expect(c.checked).toEqual(["one_ceo"]);
      expect(c.violated).toHaveLength(1);
      expect(c.violated[0].name).toBe("one_ceo");
      expect(c.violated[0].severity).toBe("error");
      const pairs = c.violated[0].violations.map((x) => [x.bindings.X, x.bindings.Y]);
      expect(pairs).toContainEqual([v("a"), v("b")]);
      expect(c.violated[0].violations[0].eids).toHaveLength(2);
      expect(c.violated[0].violations[0].valid).toEqual([{ from: Date.parse("2023-01-01"), to: null }]);
      // as of before the second CEO, nothing is violated
      expect(db.asOf({ tx: 1 }).check({ program: policies }).violated).toHaveLength(0);
      expect(db.check({ stored: "urn:tiramemsu:v:policies", only: ["one_ceo"] }).checked).toEqual(["one_ceo"]);
    } finally { cleanup(dir); }
  });

  it("enforces a program's constraints at commit", () => {
    const { db, dir } = tempDb();
    try {
      const role = v("role");
      const ceo = v("CEO");
      const policies = "constraint one_ceo error :- v:role(X, v:CEO), v:role(Y, v:CEO), X != Y.\n";
      db.transact((tx) => { tx.assert(v("a"), role, ceo); });
      let off: Ref | null = null;
      const on = db.transact((tx) => {
        tx.storeProgram("urn:tiramemsu:v:policies", policies);
        expect(tx.enforce("urn:tiramemsu:v:policies")).toBeInstanceOf(Ref);
      });
      expect(typeof (on.results[1] as { eid: number }).eid).toBe("number");

      // a dry run reports the violations a commit would be refused for
      const dry = db.transact((tx) => { tx.assert(v("b"), role, ceo); }, { dryRun: true });
      expect(dry.constraintChecks).toBeGreaterThan(0);
      expect(dry.seedRows).toBeGreaterThan(0);
      expect(dry.constraintViolations.length).toBeGreaterThan(0);
      expect(dry.constraintViolations[0].constraint).toBe("one_ceo");
      expect(dry.constraintViolations[0].severity).toBe("error");

      // a second CEO is refused, with the violations on the error
      try {
        db.transact((tx) => { tx.assert(v("b"), role, ceo); });
        throw new Error("expected ConstraintViolated");
      } catch (err) {
        const e = err as TiramemsuError;
        expect(e.code).toBe("ConstraintViolated");
        expect(e.constraint).toBe("one_ceo");
        expect(e.violations).toHaveLength(2);
        const pairs = e.violations!.map((x) => [x.bindings.X, x.bindings.Y]);
        expect(pairs).toContainEqual([v("a"), v("b")]);
        expect(e.violations![0].eids).toHaveLength(2);
        expect(e.violations![0].valid).toEqual([{ from: null, to: null }]);
      }
      expect(db.now().triples({ p: role })).toHaveLength(1);

      // budget option is accepted; a write outside the program's predicates checks nothing
      const ok = db.transact((tx) => { tx.assert(v("a"), v("name"), "Ada"); },
        { constraintBudget: { timeoutMs: 1000, maxSeedRows: 1000 } });
      expect(ok.constraintChecks).toBe(0);
      expect(ok.constraintViolations).toEqual([]);

      // turned off, the write commits
      db.transact((tx) => { off = tx.enforce("urn:tiramemsu:v:policies", false); });
      expect(off).toBeNull();
      db.transact((tx) => { tx.assert(v("b"), role, ceo); });
      expect(db.now().triples({ p: role })).toHaveLength(2);
    } finally { cleanup(dir); }
  });
});

// ---- memory checkpoints --------------------------------------------------

describe("checkpoints", () => {
  it("tags, diffs, previews and reverts", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(alice, worksAt, acme); });
      db.transact((tx) => { tx.tag("v1"); });
      db.transact((tx) => { tx.assert(v("bob"), worksAt, acme); tx.retract(1); });
      expect(db.tags().map((t) => [t.name, t.t])).toEqual([["v1", 1]]);
      expect(db.resolve("v1")).toBe(1);
      const d = db.diff("v1");
      expect(d.added).toHaveLength(1);
      expect(d.removed.map((e) => e.eid)).toEqual([1]);
      expect(db.asOf({ tag: "v1" }).triples()).toHaveLength(1);
      expect(db.previewRevert("v1").wouldCommit).toBe(true);
      const r = db.transact((tx) => { tx.revertTo("v1", { tagBefore: "pre" }); });
      expect((r.results[0] as { target: number }).target).toBe(1);
      expect(db.diff("v1", "now", { byContent: true }).added).toHaveLength(0);
      expect(() => db.transact((tx) => { tx.tag("pre"); })).toThrow(TiramemsuError);
    } finally { cleanup(dir); }
  });
});

// ---- crypto-shredding ------------------------------------------------------

describe("crypto-shredding", () => {
  it("seals a sensitive value, reads it, then erases the subject", () => {
    const { db, dir } = tempDb();
    try {
      const sensitive = iri("urn:tiramemsu:sys:sensitive");
      db.transact((tx) => {
        tx.assert(v("email"), sensitive, true);
        tx.assert(alice, v("email"), "a@x.org");
      });
      const q = "SELECT ?e WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:email> ?e }";
      expect(JSON.stringify(db.now().sparql(q))).toContain("a@x.org");
      expect(db.sealKeyStatus(alice).map((k) => [k.generation, k.live])).toEqual([[1, true]]);
      db.transact((tx) => { tx.eraseSubject(alice); });
      const after = JSON.stringify(db.now().sparql(q));
      expect(after).not.toContain("a@x.org");
      expect(after).toContain("sys:Erased");
      expect(db.sealKeyStatus(alice)[0].live).toBe(false);
    } finally { cleanup(dir); }
  });
});

// ---- peer sync -------------------------------------------------------------

describe("peer sync", () => {
  it("makes a peer and exchanges change sets", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(alice, worksAt, acme); });
      const childPath = join(dir, "peer.db");
      db.fork(childPath);
      const made = db.makePeer(childPath);
      expect([made.origin, made.new]).toEqual([2, true]);
      expect(db.origin()).toBe(1);
      expect(db.origins().map((o) => o.n)).toEqual([1, 2]);

      const child = Database.open(childPath);
      expect(child.origin()).toBe(2);
      child.transact((tx) => { tx.assert(v("bob"), worksAt, v("globex")); });
      const cs = child.exportChanges();
      expect(cs.format).toBe("tiramemsu-changeset/1");

      const preview = db.previewMerge(cs);
      expect(preview.wouldCommit).toBe(true);
      expect(preview.merge?.inserted).toHaveLength(1);
      const done = db.merge(cs);
      expect(done.inserted[0].startsWith("urn:tiramemsu:stmt:2.")).toBe(true);
      expect(db.syncPeers()[0].receivedToT).toBe(cs.toT);
      expect(() => child.merge(cs)).toThrow(TiramemsuError);
    } finally { cleanup(dir); }
  });
});

// ---- forks, merge-back and rebase ------------------------------------------

describe("forks, merge-back and rebase", () => {
  it("forks, previews, requests, declines, merges back, undoes and rebases", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(alice, worksAt, acme); });
      const childPath = join(dir, "work.db");
      const info = db.fork(childPath, { label: "work" });
      expect(info.forkT).toBe(1);
      expect(db.forks().map((f) => [f.label, f.state])).toEqual([["work", "active"]]);

      const child = Database.open(childPath);
      const cTx = child.transact((tx) => { tx.assert(alice, v("likes"), v("tea")); });
      const childEid = cTx.asserted[0];

      const prev = db.previewMergeBack(childPath);
      expect(prev.applied).toBe(false);
      expect(prev.insertedTotal).toBe(1);

      const req = db.requestMergeBack(childPath, "please review");
      expect(req.digest).toBe(prev.digest);
      expect(db.mergeRequests()).toHaveLength(1);
      db.declineMergeBack(info.uuid, "hold on");
      expect(db.forkStatus(childPath).declined).toBe("hold on");
      expect(db.mergeRequests()).toHaveLength(0);

      const merged = db.mergeBack(childPath, { expect: prev.digest });
      expect(merged.applied).toBe(true);
      expect(merged.insertedTotal).toBe(1);
      const parentEid = merged.inserted[0].parentEid;
      expect(db.mergeSource(parentEid)).toHaveLength(1);
      expect(db.resolveMerged(info.uuid, `urn:tiramemsu:stmt:${childEid}`)?.id).toBeTruthy();

      const undoPrev = db.previewUndoMergeBack(info.uuid, merged.mergeT!);
      expect(undoPrev.retractedTotal).toBe(1);
      const undone = db.undoMergeBack(info.uuid, merged.mergeT!);
      expect(undone.retractedTotal).toBe(1);

      // Rebase flow
      const oldPath = join(dir, "old.db");
      const oldInfo = db.fork(oldPath, { label: "feat" });
      const oldDb = Database.open(oldPath);
      const oTx = oldDb.transact((tx) => { tx.assert(v("bob"), v("likes"), v("coffee")); });
      db.transact((tx) => { tx.assert(v("carol"), v("likes"), v("matcha")); });

      const rbPrev = db.previewRebase(oldPath);
      expect(rbPrev.applied).toBe(false);
      expect(rbPrev.insertedTotal).toBe(1);

      const newPath = join(dir, "new.db");
      const rb = db.rebase(oldPath, newPath);
      expect(rb.applied).toBe(true);
      const newDb = Database.open(newPath);
      expect(newDb.resolveRebased(oldInfo.uuid, `urn:tiramemsu:stmt:${oTx.asserted[0]}`)?.id).toBeTruthy();
      expect(() => db.mergeBack(oldPath)).toThrow(TiramemsuError);
    } finally { cleanup(dir); }
  });

  it("accepts every OnConflict value the type declares", () => {
    const { db, dir } = tempDb();
    try {
      db.transact((tx) => { tx.assert(alice, worksAt, acme); });
      const childPath = join(dir, "work.db");
      db.fork(childPath, { label: "work" });
      const child = Database.open(childPath);
      child.transact((tx) => { tx.assert(alice, v("likes"), v("tea")); });
      const values: OnConflict[] = ["keep_both", "prefer_parent", "prefer_child"];
      for (const onConflict of values) {
        expect(db.previewMergeBack(childPath, { onConflict }).applied).toBe(false);
      }
    } finally { cleanup(dir); }
  });
});

describe("signed bundles", () => {
  // the signature below was made by the Rust facade; every binding must reproduce it
  const bundle = {"format":"tiramemsu-bundle/1","root":0,"statements":[{"id":0,"s":{"iri":"urn:tiramemsu:v:a"},"p":"urn:tiramemsu:v:p","o":{"iri":"urn:tiramemsu:v:b"}}]};
  const seed = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";

  it("signs deterministically, verifies, and refuses a change", () => {
    const { db, dir } = tempDb();
    try {
      const signed = db.signBundle(bundle, seed, 1700000000000) as any;
      expect(signed.signature.sig).toBe("b100GgJg9tduXkWSxeda5Snc-TjAyZ8-qrlKFbcPSGFA7kaUBDZHHifJMRwPbOGgP8weOdIixzzSop-NuhU8DA");
      expect(signed.signature.publicKey).toBe("iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w");
      expect(db.verifyBundle(signed).valid).toBe(true);
      const forged = JSON.parse(JSON.stringify(signed));
      forged.signature.signedAt += 1;
      const bad = db.verifyBundle(forged);
      expect(bad.valid).toBe(false);
      expect(bad.error!.code).toBe("SignatureInvalid");
      expect(db.verifyBundle(signed, { trustedKeys: ["iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w"] }).valid).toBe(true);
    } finally { cleanup(dir); }
  });

  it("imports under a trust policy and records the signer", () => {
    const a = tempDb(); const b = tempDb();
    try {
      const signed = a.db.signBundle(bundle, seed, 1) as any;
      expect(() => b.db.transact((tx) => { tx.importSignedBundle(signed, { trustedKeys: [signed.signature.publicKey.replace(/^./, "Z")] }); })).toThrow();
      const p = b.db.previewSignedBundle(signed, { trustedKeys: ["iojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w"] });
      expect(p.wouldCommit).toBe(true);
      expect(p.signer).toBe(signed.signature.keyId);
      const r = b.db.transact((tx) => { tx.importSignedBundle(signed, { requireSignature: true }); });
      expect(r.asserted.length).toBeGreaterThanOrEqual(1);
    } finally { cleanup(a.dir); cleanup(b.dir); }
  });
});

// ---- Volatile values and leases --------------------------------------------

describe("volatile values and leases", () => {
  // The same script runs in the Python tests; both must report the same outcomes.
  // @tg: verifies:: [[openspec:volatile-state#Bindings expose volatile values and leases#Same story in both bindings]]
  // @tg: verifies:: [[openspec:volatile-state#Bindings expose volatile values and leases#Held one-claim call writes nothing]]
  it("runs the shared lease story", () => {
    const { db, dir } = tempDb();
    try {
      const msg = v("msg61"), key = v("lease"), a = v("a"), b = v("b");
      // A claims; B is refused and nothing is written
      const c1 = db.claimLease(msg, key, a, 1_000, 31_000);
      expect([c1.granted, c1.lease.expiresAt]).toEqual([true, 31_000]);
      const t0 = db.transact((tx) => tx.setVolatile(msg, v("seen"), 1)).t;
      const c2 = db.claimLease(msg, key, b, 2_000, 32_000);
      expect(c2.granted).toBe(false);
      expect(c2.lease.holder).toEqual(a);
      expect([c2.lease.claimedAt, c2.lease.expiresAt]).toEqual([1_000, 31_000]);
      // A renews; the held one-claim call committed no transaction in between
      const r = db.transact((tx) => tx.claimLease(msg, key, a, 20_000, 50_000));
      expect(r.t).toBe(t0 + 1);
      expect((r.results[0] as { granted: boolean }).granted).toBe(true);
      expect(db.now().lease(msg, key, 40_000)?.expiresAt).toBe(50_000);
      // past the expiry B takes it; A's release then finds nothing of its own
      expect(db.claimLease(msg, key, b, new Date(50_000), 80_000).granted).toBe(true);
      const rel = db.transact((tx) => {
        tx.releaseLease(msg, key, a);
        tx.pruneLeases(60_000);
      });
      expect(rel.results).toEqual([{ released: false }, { pruned: 0 }]);
      const live = db.now().leases(60_000);
      expect(live.map((l) => [l.s, l.key, l.holder])).toEqual([[msg, key, b]]);
      // a required claim that is held aborts the transaction with LeaseHeld
      let err: unknown;
      try {
        db.transact((tx) => {
          tx.claimLease(msg, key, a, 61_000, 90_000, { require: true });
          tx.assert(msg, v("assignee"), a);
        });
      } catch (e) {
        err = e;
      }
      expect(err).toBeInstanceOf(TiramemsuError);
      expect((err as TiramemsuError).code).toBe("LeaseHeld");
      expect((err as TiramemsuError).holder).toEqual(b);
      expect((err as TiramemsuError).expiresAt).toBe(80_000);
      expect(db.now().triples({ s: msg, p: v("assignee") })).toEqual([]);
      // volatile values: set, read, clear
      db.transact((tx) => tx.setVolatile(alice, v("lastSeen"), 42));
      expect(db.now().values(alice, v("lastSeen"))).toEqual([42]);
      db.transact((tx) => tx.clearVolatile(alice, v("lastSeen")));
      expect(db.now().values(alice, v("lastSeen"))).toEqual([]);
    } finally {
      cleanup(dir);
    }
  });
});
