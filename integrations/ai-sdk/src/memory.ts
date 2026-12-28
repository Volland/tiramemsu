// The memory: scopes, writes, recall and thread branches over @tiramemsu/node.
// @tg: implements:: [[openspec:ai-sdk-memory#Package over the Node binding]]
import { existsSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { embedMany, type EmbeddingModel } from "ai";
import {
  Database,
  TiramemsuError,
  iri,
  stmt,
  tx as txTerm,
  type IriTerm,
  type MergeBackReport,
  type MergePolicy,
  type MergeRequest,
  type OpenOptions,
  type RecallHit,
  type Term,
  type TermInput,
  type TripleRow,
  type View,
} from "@tiramemsu/node";
import {
  DEFAULT_BASE,
  FORK_IRI_PREFIX,
  MemoryError,
  SYS_AUTHOR,
  SYS_CONFIRMED_BY,
  SYS_REASON,
  SYS_SOURCE,
  V_CONFIDENCE,
  V_NOTE,
  V_SOURCE,
  V_TEXT,
  checkName,
  decodeName,
  encodeName,
  iriOf,
  threadLabel,
} from "./names.js";

// ---- configuration -----------------------------------------------------------

/** Vectors from an AI SDK embedding model, computed with `embedMany`. */
export interface ModelEmbedding {
  model: EmbeddingModel | string;
  dimensions: number;
  /** The model's IRI in the store (default `<base>embedding/<model id>`). */
  iri?: string;
}

/** Vectors from a function of the application. */
export interface FunctionEmbedding {
  embed: (texts: string[]) => Promise<number[][]>;
  dimensions: number;
  /** The model's IRI in the store (default `<base>embedding/default`). */
  iri?: string;
}

export interface ThreadBranches {
  /** The directory fork files are written to. */
  dir: string;
  /** The parent's merge policy for `closeThread` (the store's defaults when absent). */
  policy?: MergePolicy;
  /** Milliseconds until a thread's fork is listed as expired (default 7 days). */
  expiresInMs?: number;
}

export interface MemoryOptions {
  /** The memory file to open (created when missing). Give `path` or `db`. */
  path?: string;
  /** An open database to use instead of opening `path`. */
  db?: Database;
  /** Options for opening `path`; the text index is always enabled. */
  openOptions?: OpenOptions;
  /** The IRI base names are mapped under (default `urn:tiramemsu:ai:`). */
  base?: string;
  /** `sys:author` of every transaction: an IRI, or a name under `<base>agent/`. */
  author?: string;
  /** `sys:source` of every transaction: an IRI, or a name under `<base>source/`. */
  source?: string;
  /** How vectors are computed; without it recall is text-only and no vectors are stored. */
  embedding?: ModelEmbedding | FunctionEmbedding;
  /** Thread branches: a thread writes to a fork of the memory, merged back by `closeThread`. */
  branches?: ThreadBranches;
  /** Hits per recall when the caller gives no limit (default 8). */
  recallLimit?: number;
}

/** Whose memory a call reads and writes. A scope is not access control. */
export interface Scope {
  userId: string;
  threadId?: string;
  /** Overrides the configured `sys:author` for this scope. */
  author?: string;
  /** Overrides the configured `sys:source` for this scope. */
  source?: string;
}

// ---- inputs and results --------------------------------------------------------

export type ObjectInput = string | number | boolean | { entity: string };

export interface RememberInput {
  /** A fact: subject, predicate and object. Give a fact or `text`. */
  subject?: string;
  predicate?: string;
  object?: ObjectInput;
  /** A note about the scope's user. */
  text?: string;
  /** A confidence layer, 0 to 1. */
  confidence?: number;
  /** A source layer: where the memory comes from, in words. */
  source?: string;
  /** Valid time, as an RFC 3339 instant or epoch milliseconds. */
  validFrom?: string | number;
  validTo?: string | number;
}

export interface RememberResult {
  id: number;
  new: boolean;
  /** The transaction that wrote or confirmed it. */
  t: number;
}

export interface CorrectInput {
  id: number;
  object?: ObjectInput;
  validFrom?: string | number;
  validTo?: string | number;
  reason: string;
}

export interface CorrectResult {
  id: number;
  replaces: number;
  t: number;
}

export interface ForgetInput {
  id: number;
  reason: string;
}

export interface ForgetResult {
  id: number;
  /** True when the statement was retracted; false when it stays in another scope and only left this one. */
  retracted: boolean;
  t: number;
}

export interface RecallInput {
  query: string;
  limit?: number;
  /** `"user"` also reads every thread of the user. */
  scope?: "thread" | "user";
}

export interface DirectRecallInput extends RecallInput {
  /** A past view: an instant (Date, epoch ms or RFC 3339) or `{ tx: n }`. */
  asOf?: Date | number | string | { tx: number };
}

export interface Evidence {
  confidence: number | null;
  confirmations: number;
  authors: number;
  /** The transaction that added the memory, and its instant (epoch ms). */
  tAdd: number;
  addedAt: number;
}

export type MemoryObject = string | number | boolean | { entity: string } | { iri: string } | Term;

export interface MemoryHit {
  id: number;
  kind: "fact" | "note";
  subject: string | null;
  predicate: string | null;
  object: MemoryObject;
  validFrom: string | null;
  validTo: string | null;
  score: number;
  rank: number;
  evidence: Evidence;
}

export interface RecallResult {
  hits: MemoryHit[];
  /** The channels that ran: `text`, and `vector` when an embedder is configured. */
  channels: Array<"text" | "vector">;
}

export interface CloseThreadResult {
  threadId: string;
  label: string;
  /** True when the thread's work was merged into the parent. */
  merged: boolean;
  /** The merge report (applied, or the refused preview). */
  report: MergeBackReport | null;
  /** The pending merge request recorded when the merge was not clean. */
  request: MergeRequest | null;
}

// ---- helpers ---------------------------------------------------------------------

function wrap<T>(f: () => T): T {
  try {
    return f();
  } catch (e) {
    if (e instanceof MemoryError) throw e;
    if (e instanceof TiramemsuError) throw new MemoryError(e.code, e.message);
    throw e;
  }
}

function isDatabase(x: unknown): x is Database {
  return typeof x === "object" && x !== null && typeof (x as Database).transact === "function" && typeof (x as Database).now === "function";
}

function checkKeys(input: unknown, allowed: readonly string[], what: string): Record<string, unknown> {
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    throw new MemoryError("InvalidArgument", `${what} takes an object`);
  }
  for (const k of Object.keys(input)) {
    if (!allowed.includes(k)) {
      throw new MemoryError("InvalidArgument", `${what} does not take "${k}"; it takes ${allowed.join(", ")}`);
    }
  }
  return input as Record<string, unknown>;
}

function checkTime(v: unknown, field: string): string | number | undefined {
  if (v === undefined) return undefined;
  if (typeof v === "number" && Number.isFinite(v)) return v;
  if (typeof v === "string" && !Number.isNaN(Date.parse(v))) return v;
  throw new MemoryError("InvalidArgument", `${field} must be an RFC 3339 instant or epoch milliseconds`);
}

function checkId(v: unknown): number {
  if (typeof v !== "number" || !Number.isInteger(v) || v <= 0) throw new MemoryError("InvalidArgument", "id must be a statement id");
  return v;
}

function checkReason(v: unknown): string {
  if (typeof v !== "string" || v.trim().length === 0) throw new MemoryError("InvalidArgument", "reason must be a non-empty string");
  return v.trim();
}

function iso(ms: number | null): string | null {
  return ms === null ? null : new Date(ms).toISOString();
}

function sameTerm(a: Term, b: Term): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

function stmtOf(t: Term): number | null {
  return typeof t === "object" && t !== null && "stmt" in t ? (t as { stmt: number }).stmt : null;
}

function iriString(t: Term): string | null {
  return typeof t === "object" && t !== null && "iri" in t ? (t as IriTerm).iri : null;
}

/** A bundle term (`tiramemsu-bundle/1`) as a term the binding accepts. */
function fromBundle(t: unknown): TermInput {
  if (typeof t === "string") return iri(t);
  if (typeof t !== "object" || t === null) return t as TermInput;
  const o = t as { iri?: string; lex?: string; datatype?: string; lang?: string };
  if (o.iri !== undefined) return iri(o.iri);
  if (o.lex !== undefined) {
    const xsd = "http://www.w3.org/2001/XMLSchema#";
    if (o.lang) return { lex: o.lex, lang: o.lang };
    switch (o.datatype) {
      case undefined:
      case `${xsd}string`:
        return o.lex;
      case `${xsd}boolean`:
        return o.lex === "true";
      case `${xsd}double`:
      case `${xsd}decimal`:
        return Number(o.lex);
      case `${xsd}integer`:
      case `${xsd}long`: {
        const n = Number(o.lex);
        return Number.isSafeInteger(n) ? n : BigInt(o.lex);
      }
      default:
        return { lex: o.lex, datatype: o.datatype };
    }
  }
  return t as TermInput;
}

// ---- the memory --------------------------------------------------------------------

/**
 * A tiramemsu memory for AI SDK agents. Every write is one transaction whose
 * `sys:author` and `sys:source` come from configuration; nothing is deleted.
 */
export class TiramemsuMemory {
  readonly db: Database;
  readonly base: string;
  private readonly options: MemoryOptions;
  private readonly modelIri: IriTerm | null;
  private readonly forks = new Map<string, { db: Database; path: string; uuid: string; label: string }>();

  constructor(options: MemoryOptions) {
    if (options.db !== undefined && options.path !== undefined) {
      throw new MemoryError("InvalidArgument", "give path or db, not both");
    }
    this.options = options;
    this.base = options.base ?? DEFAULT_BASE;
    if (options.db !== undefined) {
      if (!isDatabase(options.db)) throw new MemoryError("InvalidArgument", "db is not a @tiramemsu/node Database");
      this.db = options.db;
      wrap(() => this.db.enableTextIndex());
    } else if (options.path !== undefined) {
      this.db = wrap(() => Database.open(options.path as string, { ...options.openOptions, textIndex: true }));
    } else {
      throw new MemoryError("InvalidArgument", "give path or db");
    }
    const e = options.embedding;
    if (e !== undefined) {
      if (!Number.isInteger(e.dimensions) || e.dimensions <= 0) throw new MemoryError("InvalidArgument", "embedding.dimensions must be a positive integer");
      const id = "model" in e ? (typeof e.model === "string" ? e.model : e.model.modelId) : "default";
      this.modelIri = e.iri !== undefined ? iri(e.iri) : iri(`${this.base}embedding/${encodeName(id)}`);
    } else {
      this.modelIri = null;
    }
  }

  // ---- names and scopes ---------------------------------------------------------

  /** The IRI of a name the model used. */
  nameIri(name: string): IriTerm {
    return iri(`${this.base}${encodeName(name)}`);
  }

  /** The name of an IRI under the base, or null. */
  private nameOf(t: Term): string | null {
    const s = iriString(t);
    if (s === null || !s.startsWith(this.base)) return null;
    const rest = s.slice(this.base.length);
    if (rest.includes("/")) return null;
    try {
      return decodeName(rest);
    } catch {
      return null;
    }
  }

  private checkScope(scope: Scope): Scope {
    if (typeof scope !== "object" || scope === null) throw new MemoryError("InvalidArgument", "a scope is { userId, threadId? }");
    const userId = checkName(scope.userId, "userId");
    const threadId = scope.threadId === undefined ? undefined : checkName(scope.threadId, "threadId");
    return { ...scope, userId, threadId };
  }

  /** The graph of a user. */
  userGraph(userId: string): IriTerm {
    return iri(`${this.base}user/${encodeName(userId)}`);
  }

  /** The graph of a thread of a user. */
  threadGraph(userId: string, threadId: string): IriTerm {
    return iri(`${this.base}user/${encodeName(userId)}/thread/${encodeName(threadId)}`);
  }

  /** The graph a scope writes to. */
  writeGraph(scope: Scope): IriTerm {
    return scope.threadId === undefined ? this.userGraph(scope.userId) : this.threadGraph(scope.userId, scope.threadId);
  }

  /** The graphs a scope reads (design A7). */
  readGraphs(scope: Scope, view: View, widen: "thread" | "user" = "thread"): IriTerm[] {
    const user = this.userGraph(scope.userId);
    if (widen === "user" || scope.threadId === undefined) {
      if (widen !== "user") return [user];
      const prefix = `${user.iri}/thread/`;
      const threads = view
        .graphs()
        .map(iriString)
        .filter((g): g is string => g !== null && g.startsWith(prefix))
        .map((g) => iri(g));
      return [user, ...threads];
    }
    return [user, this.threadGraph(scope.userId, scope.threadId)];
  }

  /** The subject of a scope's notes. */
  private noteSubject(scope: Scope): IriTerm {
    return this.userGraph(scope.userId);
  }

  private meta(scope: Scope): Array<[IriTerm, IriTerm]> {
    const out: Array<[IriTerm, IriTerm]> = [];
    const author = scope.author ?? this.options.author;
    const source = scope.source ?? this.options.source;
    if (author !== undefined) out.push([SYS_AUTHOR, iriOf(this.base, "agent/", author)]);
    if (source !== undefined) out.push([SYS_SOURCE, iriOf(this.base, "source/", source)]);
    return out;
  }

  // ---- databases and branches ---------------------------------------------------

  /** The database a scope reads: the thread's fork once it has one. */
  private readDb(scope: Scope): Database {
    if (this.options.branches !== undefined && scope.threadId !== undefined) {
      const f = this.forks.get(scope.threadId);
      if (f !== undefined) return f.db;
    }
    return this.db;
  }

  /** The database a scope writes: with thread branches, the thread's fork, made on first write. */
  private writeDb(scope: Scope): Database {
    const b = this.options.branches;
    if (b === undefined || scope.threadId === undefined) return this.db;
    const existing = this.forks.get(scope.threadId);
    if (existing !== undefined) return existing.db;
    const label = threadLabel(scope.threadId);
    if (!existsSync(b.dir)) mkdirSync(b.dir, { recursive: true });
    const path = join(b.dir, `${label}.tm`);
    const info = wrap(() => this.db.fork(path, { label, expiresInMs: b.expiresInMs ?? 7 * 24 * 3600 * 1000 }));
    const db = wrap(() => Database.open(info.path, { ...this.options.openOptions, textIndex: true }));
    const f = { db, path: info.path, uuid: info.uuid, label };
    this.forks.set(scope.threadId, f);
    return db;
  }

  /** The fork of a thread, when thread branches made one. */
  threadFork(threadId: string): { path: string; uuid: string; label: string } | null {
    const f = this.forks.get(threadId);
    return f === undefined ? null : { path: f.path, uuid: f.uuid, label: f.label };
  }

  /**
   * Closes a thread's branch: merges it into the parent only when clean under
   * the parent's merge policy, otherwise records a pending merge request.
   */
  // @tg: implements:: [[openspec:ai-sdk-memory#Threads can write to a branch]]
  closeThread(threadId: string, note?: string): CloseThreadResult {
    const label = threadLabel(threadId);
    const f = this.forks.get(threadId);
    if (f === undefined) return { threadId, label, merged: false, report: null, request: null };
    wrap(() => f.db.sync());
    const report = wrap(() => this.db.mergeBackIfClean(f.path, this.options.branches?.policy));
    if (report.applied) {
      this.forks.delete(threadId);
      return { threadId, label, merged: true, report, request: null };
    }
    const request = wrap(() => this.db.requestMergeBack(f.path, note ?? `thread ${threadId} closed`));
    this.forks.delete(threadId);
    return { threadId, label, merged: false, report, request };
  }

  // ---- embeddings ----------------------------------------------------------------

  // @tg: implements:: [[openspec:ai-sdk-memory#Embeddings are supplied by the application]]
  private async embed(texts: string[]): Promise<number[][]> {
    const e = this.options.embedding;
    if (e === undefined || texts.length === 0) return [];
    if ("embed" in e) return e.embed(texts);
    const { embeddings } = await embedMany({ model: e.model, values: texts });
    return embeddings;
  }

  /**
   * Stores vectors for the memories that have none (statements written before
   * an embedder was configured, or by other code). Returns how many it stored.
   */
  async embedBacklog(limit = 256): Promise<number> {
    if (this.modelIri === null) return 0;
    const model = this.modelIri;
    const dimensions = this.options.embedding!.dimensions;
    wrap(() => this.db.transact((tx) => tx.defineEmbeddingModel(model, dimensions)));
    const view = this.db.now();
    const targets: Array<{ eid: number; text: string }> = [];
    // only memories: members of the package's graphs that have no vector yet
    const missing = new Set(wrap(() => view.unembedded(model)));
    const members = new Set<number>();
    for (const g of view.graphs().map(iriString)) {
      if (g === null || !g.startsWith(`${this.base}user/`)) continue;
      for (const eid of wrap(() => view.graphMembers(iri(g)))) if (missing.has(eid)) members.add(eid);
    }
    for (const eid of [...members].sort((x, y) => x - y)) {
      const b = wrap(() => view.bundle(eid)) as { statements: Array<{ id: number; p: string; o: unknown }>; root: number };
      const root = b.statements.find((s) => s.id === b.root);
      if (root === undefined) continue;
      const p = root.p;
      if (p !== V_TEXT.iri && p !== V_NOTE.iri && !p.startsWith(this.base)) continue;
      const o = fromBundle(root.o);
      if (typeof o !== "string") continue;
      targets.push({ eid, text: o });
      if (targets.length >= limit) break;
    }
    if (targets.length === 0) return 0;
    const vectors = await this.embed(targets.map((t) => t.text));
    wrap(() =>
      this.db.transact((tx) => {
        targets.forEach((t, i) => tx.setEmbedding(t.eid, model, vectors[i]));
      }),
    );
    return targets.length;
  }

  // ---- writes ----------------------------------------------------------------------

  private objectTerm(o: unknown, field = "object"): TermInput {
    if (typeof o === "string") {
      if (o.length === 0) throw new MemoryError("InvalidArgument", `${field} must not be empty`);
      return o;
    }
    if (typeof o === "number") {
      if (!Number.isFinite(o)) throw new MemoryError("InvalidArgument", `${field} must be a finite number`);
      return o;
    }
    if (typeof o === "boolean") return o;
    if (typeof o === "object" && o !== null) {
      checkKeys(o, ["entity"], field);
      return this.nameIri(checkName((o as { entity: unknown }).entity, `${field}.entity`));
    }
    throw new MemoryError("InvalidArgument", `${field} is a string, number, boolean or { entity: name }`);
  }

  private objectWords(o: TermInput): string {
    const n = typeof o === "object" && o !== null ? this.nameOf(o as Term) : null;
    return n ?? String(o);
  }

  /**
   * Remembers a fact or a note in the scope: one transaction with its layers,
   * its graph membership and, with an embedder, its vector. Remembering a live
   * memory again confirms it.
   */
  // @tg: implements:: [[openspec:ai-sdk-memory#Remember asserts with layers]]
  // @tg: implements:: [[openspec:ai-sdk-memory#Remembering again confirms]]
  // @tg: implements:: [[openspec:ai-sdk-memory#Authority comes from the application]]
  async remember(scope: Scope, input: RememberInput): Promise<RememberResult> {
    scope = this.checkScope(scope);
    const a = checkKeys(input, ["subject", "predicate", "object", "text", "confidence", "source", "validFrom", "validTo"], "remember");
    let s: TermInput, p: TermInput, o: TermInput, words: string;
    if (a.text !== undefined) {
      if (a.subject !== undefined || a.predicate !== undefined || a.object !== undefined) {
        throw new MemoryError("InvalidArgument", "remember takes a fact (subject, predicate, object) or a note (text), not both");
      }
      if (typeof a.text !== "string" || a.text.trim().length === 0) throw new MemoryError("InvalidArgument", "text must be a non-empty string");
      s = this.noteSubject(scope);
      p = V_NOTE;
      o = a.text.trim();
      words = o;
    } else {
      if (a.subject === undefined || a.predicate === undefined || a.object === undefined) {
        throw new MemoryError("InvalidArgument", "remember takes subject, predicate and object, or text");
      }
      const subject = checkName(a.subject, "subject");
      const predicate = checkName(a.predicate, "predicate");
      s = this.nameIri(subject);
      p = this.nameIri(predicate);
      o = this.objectTerm(a.object);
      words = `${subject} ${predicate} ${this.objectWords(o)}`;
    }
    let confidence: number | undefined;
    if (a.confidence !== undefined) {
      if (typeof a.confidence !== "number" || !(a.confidence >= 0 && a.confidence <= 1)) {
        throw new MemoryError("InvalidArgument", "confidence must be a number from 0 to 1");
      }
      confidence = a.confidence;
    }
    let source: string | undefined;
    if (a.source !== undefined) {
      if (typeof a.source !== "string" || a.source.trim().length === 0) throw new MemoryError("InvalidArgument", "source must be a non-empty string");
      source = a.source.trim();
    }
    const validFrom = checkTime(a.validFrom, "validFrom");
    const validTo = checkTime(a.validTo, "validTo");
    const db = this.writeDb(scope);
    const graph = this.writeGraph(scope);
    const meta = this.meta(scope);

    // a live identical memory is confirmed, never written twice
    const live = wrap(() => db.now().triples({ s, p, o })).find(
      (r) => (validFrom === undefined ? r.validFrom === null : r.validFrom === new Date(validFrom).getTime()) &&
        (validTo === undefined ? r.validTo === null : r.validTo === new Date(validTo).getTime()),
    );
    if (live !== undefined) {
      const layers = wrap(() => db.now().triples({ s: stmt(live.eid), p: V_TEXT }));
      const report = wrap(() =>
        db.transact((tx) => {
          for (const [mp, mo] of meta) tx.meta(mp, mo);
          tx.confirm(live.eid);
          tx.addToGraph(live.eid, graph);
          for (const l of layers) tx.addToGraph(l.eid, graph);
          if (confidence !== undefined) tx.assert(stmt(live.eid), V_CONFIDENCE, confidence);
          if (source !== undefined) tx.assert(stmt(live.eid), V_SOURCE, source);
        }),
      );
      return { id: live.eid, new: false, t: report.t };
    }

    const searchable = typeof o === "string";
    const [vector] = await this.embed([words]);
    const model = this.modelIri;
    const report = wrap(() =>
      db.transact((tx) => {
        for (const [mp, mo] of meta) tx.meta(mp, mo);
        const f = tx.assert(s, p, o, { validFrom, validTo, onExisting: "confirm" });
        tx.addToGraph(f, graph);
        if (confidence !== undefined) tx.assert(f, V_CONFIDENCE, confidence);
        if (source !== undefined) tx.assert(f, V_SOURCE, source);
        let carrier = f;
        if (!searchable) {
          carrier = tx.assert(f, V_TEXT, words);
          tx.addToGraph(carrier, graph);
        }
        if (model !== null && vector !== undefined) {
          tx.defineEmbeddingModel(model, this.options.embedding!.dimensions);
          tx.setEmbedding(carrier, model, vector);
        }
      }),
    );
    const id = report.refs.r1;
    return { id, new: report.asserted.includes(id), t: report.t };
  }

  /** The scope graphs `id` belongs to, and whether a graph outside the scope also holds it. */
  private membership(db: Database, scope: Scope, id: number): { graphs: IriTerm[]; shared: boolean } {
    const view = db.now();
    const mine = this.readGraphs(scope, view, "user").filter((g) => wrap(() => view.graphMembers(g)).includes(id));
    if (mine.length === 0) throw new MemoryError("NotInScope", `statement ${id} is not a memory of this scope`);
    const mineIris = new Set(mine.map((g) => g.iri));
    const shared = view
      .graphs()
      .map(iriString)
      .some((g) => g !== null && !mineIris.has(g) && wrap(() => view.graphMembers(iri(g))).includes(id));
    return { graphs: mine, shared };
  }

  private live(db: Database, id: number): TripleRow {
    const view = db.now();
    const b = wrap(() => view.bundle(id)) as { statements: Array<{ id: number; s: unknown; p: string; o: unknown }>; root: number };
    const root = b.statements.find((x) => x.id === b.root);
    if (root === undefined) throw new MemoryError("NotLive", `statement ${id} is not live`);
    const row = wrap(() => view.triples({ s: fromBundle(root.s), p: iri(root.p), o: fromBundle(root.o) })).find((r) => r.eid === id);
    if (row === undefined) throw new MemoryError("NotLive", `statement ${id} is not live`);
    return row;
  }

  /**
   * Corrects a memory: supersedes it with the new object or valid time and
   * records the reason on the transaction. The old statement stays in history.
   */
  // @tg: implements:: [[openspec:ai-sdk-memory#Correct supersedes with a reason]]
  async correct(scope: Scope, input: CorrectInput): Promise<CorrectResult> {
    scope = this.checkScope(scope);
    const a = checkKeys(input, ["id", "object", "validFrom", "validTo", "reason"], "correct_memory");
    const id = checkId(a.id);
    const reason = checkReason(a.reason);
    const validFrom = checkTime(a.validFrom, "validFrom");
    const validTo = checkTime(a.validTo, "validTo");
    if (a.object === undefined && validFrom === undefined && validTo === undefined) {
      throw new MemoryError("InvalidArgument", "correct_memory needs a new object, validFrom or validTo");
    }
    const db = this.writeDb(scope);
    const { graphs, shared } = this.membership(db, scope, id);
    if (shared) {
      throw new MemoryError("SharedMemory", `statement ${id} is also a memory of another scope; remember the corrected fact and forget this one instead`);
    }
    const old = this.live(db, id);
    const isNote = sameTerm(old.p, V_NOTE as Term);
    let o: TermInput | undefined;
    if (a.object !== undefined) {
      o = this.objectTerm(a.object);
      if (isNote && typeof o !== "string") throw new MemoryError("InvalidArgument", "a note's object is its text");
    }
    const newO = (o ?? old.o) as TermInput;
    const searchable = typeof newO === "string";
    const words = isNote
      ? String(newO)
      : `${this.nameOf(old.s) ?? JSON.stringify(old.s)} ${this.nameOf(old.p) ?? JSON.stringify(old.p)} ${this.objectWords(newO)}`;
    const [vector] = await this.embed([words]);
    const model = this.modelIri;
    const meta = this.meta(scope);
    const report = wrap(() =>
      db.transact((tx) => {
        for (const [mp, mo] of meta) tx.meta(mp, mo);
        tx.meta(SYS_REASON, reason);
        const n = tx.supersede(id, { ...(o !== undefined ? { o } : {}), ...(validFrom !== undefined ? { validFrom } : {}), ...(validTo !== undefined ? { validTo } : {}) });
        // the replayed text layer describes the old fact: retract it and write the new words
        tx.retractMatching({ s: n, p: V_TEXT });
        for (const g of graphs) tx.addToGraph(n, g);
        let carrier = n;
        if (!searchable) {
          carrier = tx.assert(n, V_TEXT, words);
          for (const g of graphs) tx.addToGraph(carrier, g);
        }
        if (model !== null && vector !== undefined) {
          tx.defineEmbeddingModel(model, this.options.embedding!.dimensions);
          tx.setEmbedding(carrier, model, vector);
        }
      }),
    );
    return { id: report.refs.r1, replaces: id, t: report.t };
  }

  /**
   * Forgets a memory: retracts it (its layers go with it) and records the
   * reason. Nothing is deleted: the memory stays in history and in as-of views.
   * A memory another scope also holds only leaves this scope.
   */
  // @tg: implements:: [[openspec:ai-sdk-memory#Forget retracts and never deletes]]
  forget(scope: Scope, input: ForgetInput): ForgetResult {
    scope = this.checkScope(scope);
    const a = checkKeys(input, ["id", "reason"], "forget_memory");
    const id = checkId(a.id);
    const reason = checkReason(a.reason);
    const db = this.writeDb(scope);
    const { graphs, shared } = this.membership(db, scope, id);
    this.live(db, id);
    const textLayers = shared ? wrap(() => db.now().triples({ s: stmt(id), p: V_TEXT })).map((r) => r.eid) : [];
    const meta = this.meta(scope);
    const report = wrap(() =>
      db.transact((tx) => {
        for (const [mp, mo] of meta) tx.meta(mp, mo);
        tx.meta(SYS_REASON, reason);
        if (shared) {
          for (const g of graphs) {
            tx.removeFromGraph(id, g);
            for (const l of textLayers) tx.removeFromGraph(l, g);
          }
        } else {
          tx.retract(id);
        }
      }),
    );
    return { id, retracted: !shared, t: report.t };
  }

  // ---- recall -------------------------------------------------------------------------

  /** The store's evidence of fact `row`, read in `view` the way recall computes it. */
  private factEvidence(db: Database, view: View, row: TripleRow, layerHit: RecallHit): Evidence {
    const me = stmt(row.eid);
    let confidence: number | null = null;
    for (const r of wrap(() => view.triples({ s: me, p: V_CONFIDENCE }))) {
      const x = typeof r.o === "number" ? r.o : typeof r.o === "bigint" ? Number(r.o) : NaN;
      if (!Number.isNaN(x)) confidence = confidence === null ? x : Math.max(confidence, x);
    }
    const confirmations = wrap(() => view.triples({ s: me, p: SYS_CONFIRMED_BY }));
    const subjects: TermInput[] = [txTerm(row.tAdd)];
    for (const c of confirmations) {
      if (typeof c.o === "object" && c.o !== null && "tx" in c.o) subjects.push(c.o as TermInput);
    }
    for (const m of wrap(() => db.mergeSource(row.eid))) {
      if (m.op !== "retract") subjects.push(iri(`${FORK_IRI_PREFIX}${m.fork}/tx/${m.childT}`));
    }
    const authors = new Set<string>();
    for (const t of subjects) for (const r of wrap(() => view.triples({ s: t, p: SYS_AUTHOR }))) authors.add(JSON.stringify(r.o));
    // the package writes a text layer in its fact's transaction (remember and
    // correct alike), so the layer's instant is the fact's
    return { confidence, confirmations: confirmations.length, authors: authors.size, tAdd: row.tAdd, addedAt: layerHit.evidence.addedAt };
  }

  private hitOf(db: Database, view: View, h: RecallHit): MemoryHit | null {
    const evidence = (e: RecallHit["evidence"]): Evidence => ({
      confidence: e.confidence,
      confirmations: e.confirmations,
      authors: e.authors,
      tAdd: e.tAdd,
      addedAt: e.addedAt,
    });
    const factId = sameTerm(h.p, V_TEXT as Term) ? stmtOf(h.s) : null;
    if (factId !== null) {
      const b = wrap(() => view.bundle(factId)) as { statements: Array<{ id: number; s: unknown; p: string; o: unknown }>; root: number };
      const root = b.statements.find((x) => x.id === b.root);
      if (root === undefined) return null;
      const s = fromBundle(root.s);
      const p = iri(root.p);
      const o = fromBundle(root.o);
      const row = wrap(() => view.triples({ s, p, o })).find((r) => r.eid === factId);
      if (row === undefined) return null;
      return {
        id: factId,
        kind: "fact",
        subject: this.nameOf(row.s),
        predicate: this.nameOf(row.p),
        object: this.objectOut(row.o),
        validFrom: iso(row.validFrom),
        validTo: iso(row.validTo),
        score: h.score,
        rank: h.rank,
        evidence: this.factEvidence(db, view, row, h),
      };
    }
    const row = wrap(() => view.triples({ s: h.s as TermInput, p: h.p as TermInput, o: h.o as TermInput })).find((r) => r.eid === h.eid);
    const note = sameTerm(h.p, V_NOTE as Term);
    return {
      id: h.eid,
      kind: note ? "note" : "fact",
      subject: note ? null : this.nameOf(h.s),
      predicate: note ? null : this.nameOf(h.p),
      object: this.objectOut(h.o),
      validFrom: iso(row?.validFrom ?? null),
      validTo: iso(row?.validTo ?? null),
      score: h.score,
      rank: h.rank,
      evidence: evidence(h.evidence),
    };
  }

  private objectOut(o: Term): MemoryObject {
    const n = this.nameOf(o);
    if (n !== null) return { entity: n };
    return o as MemoryObject;
  }

  private viewOf(db: Database, asOf: DirectRecallInput["asOf"]): View {
    if (asOf === undefined) return db.now();
    if (typeof asOf === "object" && !(asOf instanceof Date)) return db.asOf({ tx: asOf.tx });
    return db.asOf({ instant: asOf });
  }

  /**
   * Recalls the scope's memories for `query`: one hybrid recall (text, and
   * vector with an embedder) over the scope's graphs, in the store's rank order,
   * each hit with the store's evidence.
   */
  // @tg: implements:: [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence]]
  // @tg: implements:: [[openspec:ai-sdk-memory#Memories are scoped by named graph]]
  async recall(scope: Scope, input: DirectRecallInput): Promise<RecallResult> {
    scope = this.checkScope(scope);
    const a = checkKeys(input, ["query", "limit", "scope", "asOf"], "recall");
    if (typeof a.query !== "string" || a.query.trim().length === 0) throw new MemoryError("InvalidArgument", "query must be a non-empty string");
    const query = a.query.trim();
    const limit = a.limit === undefined ? (this.options.recallLimit ?? 8) : a.limit;
    if (typeof limit !== "number" || !Number.isInteger(limit) || limit < 1 || limit > 100) {
      throw new MemoryError("InvalidArgument", "limit must be an integer from 1 to 100");
    }
    if (a.scope !== undefined && a.scope !== "thread" && a.scope !== "user") throw new MemoryError("InvalidArgument", 'scope is "thread" or "user"');
    const db = this.readDb(scope);
    const view = this.viewOf(db, input.asOf);
    const graphs = this.readGraphs(scope, view, (a.scope as "thread" | "user" | undefined) ?? "thread");
    const [vector] = await this.embed([query]);
    const channels: Array<"text" | "vector"> = vector !== undefined && this.modelIri !== null ? ["text", "vector"] : ["text"];
    const hits = wrap(() =>
      view.recall({
        text: query,
        mode: "any",
        ...(channels.includes("vector") ? { model: this.modelIri as IriTerm, vector } : {}),
        limit,
        graphs,
      }),
    );
    const out: MemoryHit[] = [];
    const seen = new Set<number>();
    for (const h of hits) {
      const m = this.hitOf(db, view, h);
      if (m === null || seen.has(m.id)) continue;
      seen.add(m.id);
      out.push(m);
    }
    return { hits: out, channels };
  }
}
