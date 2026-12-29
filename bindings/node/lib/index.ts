// @tiramemsu/node — a bitemporal, never-forget triple store on SQLite for Node.js.
//
// The native addon (src/lib.rs) exchanges JSON strings with tiramemsu-json; this
// wrapper gives those calls typed, idiomatic names. See README.md for usage.

import { createRequire } from "node:module";

// ---- Native addon -------------------------------------------------------

interface NativeInstance {
  call(op: string, args: string): string;
}
interface NativeModule {
  Native: new (path: string, options?: string | null) => NativeInstance;
}

function loadNative(): NativeModule {
  const require = createRequire(import.meta.url);
  const target = `${process.platform}-${process.arch}`;
  for (const file of [`../tiramemsu.${target}.node`, "../tiramemsu.node"]) {
    try {
      return require(file) as NativeModule;
    } catch (e) {
      if ((e as NodeJS.ErrnoException).code !== "MODULE_NOT_FOUND") throw e;
    }
  }
  throw new Error(
    `@tiramemsu/node has no prebuilt binary for ${target}; ` +
      `build it with \`npm run build:native\` in a checkout of https://github.com/Volland/tiramemsu`,
  );
}

const _native = loadNative();

// ---- Terms ---------------------------------------------------------------

/** A named node (IRI). */
export type IriTerm = { readonly iri: string };
/** An anonymous node (internal id, assigned by the store). */
export type NodeTerm = { readonly node: number };
/** A blank node. */
export type BNodeTerm = { readonly bnode: number };
/** A reference to a statement by its eid. */
export type StmtTerm = { readonly stmt: number };
/** A reference to a transaction by its id. */
export type TxTerm = { readonly tx: number };
/** A typed or language-tagged literal. */
export type LiteralTerm = { readonly lex: string; readonly datatype?: string; readonly lang?: string };

/**
 * A decoded term from the database. Plain strings, numbers and booleans are returned
 * as-is. Integers beyond 2^53 are returned as `bigint` (bridge form `{"$int":"..."}`), and an
 * `xsd:dateTime` is returned as a `Date`.
 */
export type Term =
  | string
  | number
  | boolean
  | bigint
  | Date
  | IriTerm
  | NodeTerm
  | BNodeTerm
  | StmtTerm
  | TxTerm
  | LiteralTerm;

/**
 * A value accepted as a term argument. Accepts all Term values, plus:
 * - `Date` → xsd:dateTime literal
 * - `bigint` → `{"$int":"…"}`
 * - `Ref` → a named handle from an earlier op in the same transaction
 */
export type TermInput = Term | Date | Ref;

// ---- Term helpers --------------------------------------------------------

/** Constructs an IRI term. */
export function iri(s: string): IriTerm { return { iri: s }; }
/** Constructs a typed or language literal. */
export function literal(lex: string, opts?: { datatype?: string; lang?: string }): LiteralTerm {
  return opts ? { lex, ...opts } : { lex };
}
/** Constructs an anonymous-node term (internal id). */
export function node(n: number): NodeTerm { return { node: n }; }
/** Constructs a blank-node term. */
export function bnode(n: number): BNodeTerm { return { bnode: n }; }
/** Constructs a statement-reference term. */
export function stmt(eid: number): StmtTerm { return { stmt: eid }; }
/** Constructs a transaction-reference term. */
export function tx(n: number): TxTerm { return { tx: n }; }

/**
 * A handle returned by `assert`, `create`, `supersede` and `newNode` inside a
 * transaction callback. Pass it as `s`, `o` or `eid` to a later op in the same
 * callback; the bridge resolves it to the actual eid at commit time.
 */
export class Ref {
  /** @internal */ constructor(/** @internal */ readonly _refName: string) {}
}

function isRef(t: unknown): t is Ref { return t instanceof Ref; }

function toJson(t: TermInput): unknown {
  if (t instanceof Date) return { lex: t.toISOString(), datatype: "http://www.w3.org/2001/XMLSchema#dateTime" };
  if (typeof t === "bigint") return { $int: t.toString() };
  if (isRef(t)) return { ref: t._refName };
  return t; // string | number | boolean | IriTerm | NodeTerm | ...
}

function fromJson(j: unknown): Term {
  if (typeof j === "string" || typeof j === "number" || typeof j === "boolean") return j;
  if (j !== null && typeof j === "object" && "$int" in j) {
    return BigInt((j as { $int: string }).$int);
  }
  if (
    j !== null &&
    typeof j === "object" &&
    (j as { datatype?: string }).datatype === "http://www.w3.org/2001/XMLSchema#dateTime" &&
    typeof (j as { lex?: unknown }).lex === "string"
  ) {
    const d = new Date((j as { lex: string }).lex);
    if (!Number.isNaN(d.getTime())) return d;
  }
  return j as Term;
}

/** Converts a time argument to the form the bridge accepts (epoch-ms or RFC 3339 string). */
function timeArg(t: Date | number | string): number | string {
  return t instanceof Date ? t.getTime() : t;
}

// ---- Error ---------------------------------------------------------------

/**
 * An error from a tiramemsu operation. The `code` field is a machine-readable string,
 * e.g. `Parse`, `NotLive`, `InvalidArgument`, `Unsupported`. See README for the full list.
 */
export class TiramemsuError extends Error {
  /** With code `ConstraintViolated`: the enforced program whose constraint failed. */
  program?: string;
  /** With code `ConstraintViolated`: the failed constraint's name. */
  constraint?: string;
  /** With code `ConstraintViolated`: the violations the transaction would have introduced. */
  violations?: ConstraintViolation[];
  /** With code `LeaseHeld`: the holder of the live lease that refused a required claim. */
  holder?: Term;
  /** With code `LeaseHeld`: the caller instant (epoch ms) of the live lease's latest claim. */
  claimedAt?: number;
  /** With code `LeaseHeld`: the caller instant (epoch ms) the live lease expires at. */
  expiresAt?: number;

  constructor(message: string, public readonly code: string) {
    super(message);
    this.name = "TiramemsuError";
  }
}

function parseError(e: unknown): TiramemsuError {
  const msg = e instanceof Error ? e.message : String(e);
  const prefix = "tiramemsu:";
  if (msg.startsWith(prefix)) {
    let obj: Record<string, unknown>;
    try {
      obj = JSON.parse(msg.slice(prefix.length)) as Record<string, unknown>;
    } catch {
      return new TiramemsuError(msg, "Error");
    }
    const err = new TiramemsuError(String(obj.message), String(obj.code));
    if (typeof obj.program === "string") err.program = obj.program;
    if (typeof obj.constraint === "string") err.constraint = obj.constraint;
    if (Array.isArray(obj.violations)) {
      err.violations = (obj.violations as Array<Record<string, unknown>>).map(decodeConstraintViolation);
    }
    if (obj.holder !== undefined) err.holder = fromJson(obj.holder);
    if (typeof obj.claimedAt === "number") err.claimedAt = obj.claimedAt;
    if (typeof obj.expiresAt === "number") err.expiresAt = obj.expiresAt;
    return err;
  }
  return new TiramemsuError(msg, "Error");
}

function callNative(db: NativeInstance, op: string, args: unknown): unknown {
  try {
    return JSON.parse(db.call(op, JSON.stringify(args)));
  } catch (e) {
    throw parseError(e);
  }
}

// ---- Result types --------------------------------------------------------

/** A lease: who holds it and its caller instants (epoch ms). Live at `at` while `at < expiresAt`. */
export interface Lease {
  holder: Term;
  claimedAt: number;
  expiresAt: number;
}

/** A lease with the `(s, key)` pair it is on, as `View.leases` returns it. */
export interface KeyedLease extends Lease {
  s: Term;
  key: Term;
}

/**
 * The outcome of a claim: `granted` with the caller's lease, or not granted with the live
 * holder's lease (and nothing written).
 */
export interface LeaseClaimResult {
  granted: boolean;
  lease: Lease;
}

/** Options of a lease claim. */
export interface ClaimLeaseOpts {
  /** Fail the whole transaction with `LeaseHeld` when another holder's lease is live. */
  require?: boolean;
}

function decodeLease(j: Record<string, unknown>): Lease {
  return { holder: fromJson(j.holder), claimedAt: j.claimedAt as number, expiresAt: j.expiresAt as number };
}

function claimLeaseOp(
  s: TermInput,
  key: TermInput,
  holder: TermInput,
  at: Date | number | string,
  until: Date | number | string,
  opts?: ClaimLeaseOpts,
): Record<string, unknown> {
  const op: Record<string, unknown> = {
    op: "claimLease",
    s: toJson(s),
    key: toJson(key),
    holder: toJson(holder),
    at: timeArg(at),
    until: timeArg(until),
  };
  if (opts?.require) op.require = true;
  return op;
}

/** One SELECT row: variable name → decoded Term. */
export type SelectRow = Record<string, Term>;

/** A discriminated SPARQL result. */
export type SparqlResult =
  | {
      kind: "select";
      vars: string[];
      rows: SelectRow[];
      /** With `{ provenance: true }`: the statements behind each row, parallel to `rows`. */
      provenance?: StmtTerm[][];
      /**
       * With `{ provenance: true }`: the query parts whose statements are not cited
       * (`"recursivePath"`); empty when the provenance is complete.
       */
      provenanceGaps?: string[];
      /** With `{ pathCompleteness: true }`: how completely the property paths were evaluated (`null`: no path ran). */
      pathCompleteness?: PathCompleteness | null;
    }
  | { kind: "ask"; value: boolean }
  | { kind: "graph"; triples: Array<{ s: Term; p: Term; o: Term }> }
  | { kind: "update"; report: Report };

/** A Cypher read result. */
export interface CypherResult {
  columns: string[];
  rows: unknown[][];
  /** With `{ pathCompleteness: true }`: how completely the variable-length patterns were evaluated (`null`: none ran). */
  pathCompleteness?: PathCompleteness | null;
}

/**
 * How completely a path search was evaluated: `exhaustive` (no state left to
 * expand), `bound` (an explicit hop bound stopped it: complete within the bound) or
 * `cap` (the configured `pathMaxHops` stopped an unbounded pattern: longer paths
 * may exist). A search over `pathMaxStates` fails with `PathLimitExceeded` instead.
 */
export interface PathCompleteness {
  kind: "exhaustive" | "bound" | "cap";
  /** The hop limit that stopped the search, if one did. */
  maxHops: number | null;
  /** False only for `cap`. */
  complete: boolean;
}

/** The result of `View.pathReport`: the rows of `View.path` and the completeness. */
export interface PathReport {
  rows: PathRow[];
  completeness: PathCompleteness;
}

/** One statement row with bitemporal metadata. */
export interface TripleRow {
  eid: number;
  s: Term;
  p: Term;
  o: Term;
  tAdd: number;
  tRet: number | null;
  validFrom: number | null;
  validTo: number | null;
  retKind: "explicit" | "cascade" | "supersede" | "cardinality" | null;
}

/** A path search result row. */
export interface PathRow {
  start: Term;
  end: Term;
  hops: number;
  path: {
    nodes: Term[];
    hops: Array<{ eid: Term; predicate: Term; dir: "out" | "in"; kind: string }>;
  } | null;
  /** Arrival instant (epoch ms) of a time-respecting search, otherwise `null`. */
  arrival: number | null;
}

/** Options for `View.path`. */
export interface PathOptions {
  mode?: "reach" | "trail" | "anyShortest" | "allShortest";
  maxHops?: number;
  /** Only hops whose statements belong to one of these graphs (a term that is not stored names no graph). */
  graphs?: TermInput[];
  /** Earliest-arrival evaluation: each hop must start no earlier than the previous one, optionally after `after`. */
  timeRespecting?: boolean | { after?: Date | number | string };
  /** Without `maxHops`, stop at the database's `pathMaxHops` cap (as a Cypher `*` does); see `pathReport`. */
  capped?: boolean;
}

/** A `tiramemsu-bundle/1` JSON document: a statement with its layers and evidence. */
export type Bundle = Record<string, unknown>;

/** A bundle with its Ed25519 signature: the envelope `tiramemsu-signed-bundle/1`. */
export type SignedBundle = Record<string, unknown>;

/** The trust policy of a signed import or preview. Keys are base64url public keys. */
export interface SignedImportOptions {
  /** Accepted signers; empty or absent accepts any valid signature. */
  trustedKeys?: string[];
  /** Refuse a bundle that is not signed. */
  requireSignature?: boolean;
  /** Confirm the statements the import finds already in place. */
  confirmExisting?: boolean;
}

/** The result of `Database.verifyBundle`. */
export interface BundleVerification {
  valid: boolean;
  keyId: string;
  signedAt: number;
  error: { code: string; message: string } | null;
}

/** The result of an `importBundle` op. */
export interface ImportedBundle {
  root: number;
  statements: Array<{ id: string; eid: number; new: boolean }>;
}

/** An event log entry. */
export interface EventRow {
  t: number;
  eid: number;
  op: "assert" | "retract";
  kind: string | null;
}

/** A retracted statement in a report. */
export interface RetractedRecord { eid: number; kind: string }
/** A superseded pair in a report. */
export interface SupersededRecord { old: number; new: number }

/** The result of a committed (or dry-run) transaction. */
export interface Report {
  t: number;
  instant: number;
  asserted: number[];
  existing: number[];
  retracted: RetractedRecord[];
  superseded: SupersededRecord[];
  memberships: number[];
  membershipsRetracted: RetractedRecord[];
  /** Seeded constraint checks run at commit for enforced programs. */
  constraintChecks: number;
  /** Delta rows that seeded those checks. */
  seedRows: number;
  /**
   * Violations found at commit that do not refuse it: `warn` constraints of enforced
   * programs, and on a dry run also the `error` violations a commit would be refused for.
   */
  constraintViolations: ConstraintViolation[];
  /** One result object per op, in order. */
  results: unknown[];
  /** Named refs from `as` labels, mapping name → eid. */
  refs: Record<string, number>;
}

// ---- Decode helpers ------------------------------------------------------

function decodeSparql(r: Record<string, unknown>): SparqlResult {
  if (r.kind === "select") {
    const rows = (r.rows as Record<string, unknown>[]).map((row) => {
      const out: SelectRow = {};
      for (const [k, v] of Object.entries(row)) out[k] = fromJson(v);
      return out;
    });
    const out: SparqlResult = { kind: "select", vars: r.vars as string[], rows };
    if (r.provenance) out.provenance = r.provenance as StmtTerm[][];
    if (r.provenanceGaps) out.provenanceGaps = r.provenanceGaps as string[];
    if ("pathCompleteness" in r) out.pathCompleteness = r.pathCompleteness as PathCompleteness | null;
    return out;
  }
  if (r.kind === "ask") return { kind: "ask", value: r.value as boolean };
  if (r.kind === "graph") {
    const triples = (r.triples as Array<Record<string, unknown>>).map((t) => ({
      s: fromJson(t.s), p: fromJson(t.p), o: fromJson(t.o),
    }));
    return { kind: "graph", triples };
  }
  if (r.kind === "update") return { kind: "update", report: r.report as Report };
  throw new TiramemsuError(`unknown SPARQL result kind: ${String(r.kind)}`, "Error");
}

/** Decodes one row of the bridge's `path` operation. */
function decodePathRow(r: Record<string, unknown>): PathRow {
  return {
    start: fromJson(r.start),
    end: fromJson(r.end),
    hops: r.hops as number,
    path: r.path
      ? {
          nodes: ((r.path as { nodes: unknown[] }).nodes).map(fromJson),
          hops: ((r.path as { hops: Array<Record<string, unknown>> }).hops).map((h) => ({
            eid: fromJson(h.eid),
            predicate: fromJson(h.predicate),
            dir: h.dir as "out" | "in",
            kind: h.kind as string,
          })),
        }
      : null,
    arrival: (r.arrival ?? null) as number | null,
  };
}

function decodeTriple(t: Record<string, unknown>): TripleRow {
  return {
    eid: t.eid as number,
    s: fromJson(t.s), p: fromJson(t.p), o: fromJson(t.o),
    tAdd: t.tAdd as number,
    tRet: t.tRet as number | null,
    validFrom: t.validFrom as number | null,
    validTo: t.validTo as number | null,
    retKind: (t.retKind ?? null) as TripleRow["retKind"],
  };
}

// ---- View ----------------------------------------------------------------

/** Options for opening a database. */
export interface OpenOptions {
  readers?: number;
  busyTimeoutMs?: number;
  termCacheCapacity?: number;
  optimizeEvery?: number;
  pathMaxHops?: number;
  pathMaxStates?: number;
  /** How long a read waits for a free reader before failing with `PoolTimeout` (default: no limit). */
  readerTimeoutMs?: number;
  /** Build the derived text index at open so `View.textSearch` can run (default: false; ignored without FTS5). */
  textIndex?: boolean;
  /** Crypto-shredding switch (default true). With `false`, sealing or reading a sealed value fails. */
  sealing?: boolean;
  /** A 256-bit key-encryption key as 64 hex digits: sealing keys are then stored wrapped under it. */
  keyEncryptionKey?: string;
  /**
   * Route pure cyclic patterns (triangles and longer cycles) to the native leapfrog-triejoin
   * operator when the estimate policy agrees (default: false). Results are identical either way.
   */
  lftj?: boolean;
  /** The LFTJ estimate threshold: some pattern must match at least this many statements (default 100000; 0 = always). */
  lftjMinRows?: number;
  /** The backend of a new file: "auto" (SQLite), "sqlite" or "redb". An existing file is detected from its header. */
  backend?: "auto" | "sqlite" | "redb";
  /** When commits become durable: "normal" (default), "immediate" or "none". */
  durability?: "normal" | "immediate" | "none";
  /** redb group commit: the longest a normal commit stays non-durable (default 50). */
  flushIntervalMs?: number;
  /** redb group commit: a normal commit after this many non-durable ones is durable (default 1000). */
  flushCommits?: number;
  /** SQLite: the writer's page cache in bytes (default 64 MiB; 0 leaves SQLite's own default). */
  sqliteCacheSize?: number;
  /** SQLite: how much of the file each reader maps into memory, in bytes (default 256 MiB; 0 turns it off). SQLite caps it at just under 2 GiB. */
  sqliteMmapSize?: number;
  /** Fail with `AlreadyExists` when the file exists (default: false). */
  create?: boolean;
}

/** How one region of an explained query runs and why. */
export interface ExplainRegion {
  kind: "sql" | "nativePath" | "nativeLftj" | "native";
  note:
    | "none"
    | "cyclicLftjDisabled"
    | "lftjUnavailable"
    | "lftjUnsupportedShape"
    | "lftjBelowEstimate"
    | "lftjNative"
    | "pathForward"
    | "pathInverted";
  /** The SQL aliases of the region (`t0`, … or `p0`). */
  aliases: string[];
  /** The `EXPLAIN QUERY PLAN` rows of this region. */
  queryPlan: string[];
}

/** The explained plan of a query (`View.explainSparql`); the query is not run. */
export interface Explain {
  regions: ExplainRegion[];
  /** The generated SQL, or `null` when the query is empty by construction. */
  sql: string | null;
  shortCircuit: boolean;
  queryPlan: string[];
}

/** Options for `View.textSearch`. */
export interface TextSearchOptions {
  /** How the words combine: every word (default), any word, or the words as a phrase. */
  mode?: "all" | "any" | "phrase";
  /** Only statements that are members of one of these graphs (a term that is not stored names no graph). */
  graphs?: TermInput[];
  /** Only statements with one of these predicates. */
  predicates?: TermInput[];
  /** At most this many hits, after ranking. */
  limit?: number;
  /** The predicate read as the confidence layer (default `v:confidence`). */
  confidence?: TermInput;
}

/** One text recall hit: the statement, its lexical score, its rank and its evidence. */
export interface TextHit {
  eid: number;
  s: Term;
  p: Term;
  o: Term;
  /** The matched string. */
  text: string;
  /** The language tag of a language-tagged string, else `null`. */
  lang: string | null;
  /** Lexical relevance (negated FTS5 bm25: larger is better). */
  score: number;
  /** 1-based rank under the policy `tiramemsu-text-rank/1`. */
  rank: number;
  evidence: {
    /** The largest numeric confidence layer, or `null` when the statement has none (never invented). */
    confidence: number | null;
    confirmations: number;
    authors: number;
    tAdd: number;
    addedAt: number;
  };
}

/** The evidence of a recall hit, read in the query's view. */
export interface HitEvidence {
  /** The largest numeric confidence layer, or `null` when the statement has none (never invented). */
  confidence: number | null;
  confirmations: number;
  authors: number;
  tAdd: number;
  addedAt: number;
}

/** An embedding model: its IRI as a plain string, or an IRI term. */
export type ModelInput = string | Term;

/** Options for `Tx.defineEmbeddingModel`. */
export interface EmbeddingModelOptions {
  /** How vectors are compared (default `"cosine"`). */
  metric?: "cosine" | "dot" | "l2";
  /** How vectors are stored (default `"f32"`). */
  encoding?: "f32" | "f16";
}

/** Options for `View.vectorSearch`. */
export interface VectorSearchOptions {
  /** At most this many hits (default 10). */
  limit?: number;
  /** Only statements in one of these graphs (membership visible in the view). */
  graphs?: TermInput[];
  /** Only statements with one of these predicates. */
  predicates?: TermInput[];
  /** Score only this many candidates chosen by sign-bit distance, then re-rank exactly. */
  prefilter?: number;
  /** The confidence predicate (default `v:confidence`). */
  confidence?: TermInput;
}

/** One vector recall hit. */
export interface VectorHit {
  eid: number;
  s: Term;
  p: Term;
  o: Term;
  /** Larger is closer: cosine similarity, dot product or negated L2 distance. */
  similarity: number;
  /** 1-based rank under the policy `tiramemsu-vector-rank/1`. */
  rank: number;
  evidence: HitEvidence;
}

/** The result of `View.vectorSearch`. */
export interface VectorResult {
  hits: VectorHit[];
  /** Visible embeddings considered. */
  candidates: number;
  /** False after a prefilter, whose cut may have dropped a closer statement. */
  exact: boolean;
}

/** Options for `View.recall`: give `text`, a `model` with a `vector`, or both. */
export interface RecallOptions {
  text?: string;
  mode?: "all" | "any" | "phrase";
  model?: ModelInput;
  vector?: number[];
  /** At most this many fused hits (default 10). */
  limit?: number;
  /** Candidates per channel (default max(4 × limit, 50)). */
  depth?: number;
  /** Per hit, add up to this many layers and subject facts (default 0). */
  expand?: number;
  graphs?: TermInput[];
  predicates?: TermInput[];
}

/** One hybrid recall hit. Expanded statements have `score` 0 and `via` set. */
export interface RecallHit {
  eid: number;
  s: Term;
  p: Term;
  o: Term;
  /** The reciprocal-rank fusion score. */
  score: number;
  rank: number;
  lexical: number | null;
  similarity: number | null;
  textRank: number | null;
  vectorRank: number | null;
  evidence: HitEvidence;
  /** For an expanded statement: the hit it was reached from. */
  via: number | null;
}

function modelJson(m: ModelInput): unknown {
  return typeof m === "string" ? m : toJson(m);
}

/** Options for `View.conflicts`. */
export interface ConflictOptions {
  /** Only this subject (a term that is not stored matches nothing). */
  s?: TermInput;
  /** Only this predicate (by default every predicate outside `sys:`). */
  p?: TermInput;
  /** At most this many conflicts, in subject/predicate order. */
  limit?: number;
  /** The predicate read as the confidence layer (default `v:confidence`). */
  confidence?: TermInput;
  /** The predicate read as the statement's source layer (default `v:source`). */
  source?: TermInput;
}

/** The attributed evidence of one statement in a conflict; absent layers are `null` or empty, never invented. */
export interface ConflictEvidence {
  eid: number;
  validFrom: number | null;
  validTo: number | null;
  /** The asserting transaction and its instant. */
  tAdd: number;
  addedAt: number;
  /** The largest numeric confidence layer, or `null` when the statement has none. */
  confidence: number | null;
  /** The transactions that confirmed it. */
  confirmedBy: number[];
  /** `sys:author` of the asserting and confirming transactions. */
  authors: Term[];
  /** `sys:source` of the asserting and confirming transactions. */
  sources: Term[];
  /** The objects of its source-layer statements. */
  sourceLayer: Term[];
}

/** One disagreeing value with the statements that support it. */
export interface ConflictValue {
  o: Term;
  statements: ConflictEvidence[];
}

/** A subject/predicate pair with distinct objects valid at the same time. */
export interface Conflict {
  s: Term;
  p: Term;
  /** The predicate is declared `sys:cardinality sys:many` (several values may be intended). */
  declaredMany: boolean;
  /** The maximal valid intervals where two or more objects hold (`null` = unbounded). */
  overlaps: Array<{ validFrom: number | null; validTo: number | null }>;
  values: ConflictValue[];
}

/** The result of `Database.previewBundle`: a dry-run import, nothing committed. */
export interface BundlePreview {
  /** True when the import would commit if nothing changes first. */
  wouldCommit: boolean;
  /** The schema failure the import would raise, or `null`. */
  failure: { code: string; message: string } | null;
  /** The root's eid, or `null` on failure. */
  root: number | null;
  /** Where each bundle statement would land (`new: false` reuses a live statement), or `null` on failure. */
  statements: Array<{ id: number; eid: number; new: boolean }> | null;
  /** The dry-run report (proposed, reused, retracted by cardinality one, memberships), or `null` on failure. */
  report: Omit<Report, "results" | "refs"> | null;
  /** Ids the dry run allocated; they are never issued again. */
  burned: { statements: number[]; nodes: number; blankNodes: number; terms: number };
  /** The committed transaction the preview read (`basis`), the would-be `t` and instant. Nothing is reserved. */
  scope: { basis: number; t: number; instant: number; reserved: false };
}

/**
 * The bounds of one call, for `View.withBudget` and the `budget` transaction option.
 * Every field is optional and independent; an empty budget bounds nothing.
 * Failures are `TiramemsuError`s with code `DeadlineExceeded`, `Cancelled`,
 * `PoolTimeout` or `ResultLimitExceeded`; a stopped write commits nothing.
 */
export interface QueryBudget {
  /** The longest the whole call may take. */
  timeoutMs?: number;
  /** How long to wait for a free reader (overrides `OpenOptions.readerTimeoutMs`). */
  readerTimeoutMs?: number;
  /** The most rows the call may decode, across every statement it runs. */
  maxRows?: number;
  /** The most decoded result bytes the call may produce. */
  maxBytes?: number;
  /** A key that `Database.cancel(key)` uses to stop the call. */
  cancelKey?: string;
}

/** The freshness of a saved answer: only a successful `refreshAnswer` returns it to `fresh`. */
export type AnswerStatus = "fresh" | "recheck" | "stale";

/**
 * Why the cited statements of a saved answer do not prove its freshness:
 * `mutableView`, `noProvenance`, `negativePattern`, `existsPattern`,
 * `recursivePath`, `virtualPredicate`, `volatile` or `clock`.
 */
export type CoverageReason =
  | "mutableView"
  | "noProvenance"
  | "negativePattern"
  | "existsPattern"
  | "recursivePath"
  | "virtualPredicate"
  | "volatile"
  | "clock";

/** What to save with `Database.saveAnswer`. */
export interface SavedQueryInput {
  /** The query text (SPARQL SELECT or ASK, or read-only Cypher). */
  text: string;
  /** Default `"sparql"`. */
  language?: "sparql" | "cypher";
  /** Cypher parameters (SPARQL takes none). */
  params?: Record<string, unknown>;
  /** The view the query runs on (default: `db.now()`). */
  view?: View;
}

/** One logical invalidation, reported once by `Database.checkSavedAnswers`. */
export interface Invalidation {
  name: string;
  status: AnswerStatus;
  /** `supportRetracted` (stale), `insertion`, `retraction`, `transaction` or `clock` (recheck). */
  cause: "supportRetracted" | "insertion" | "retraction" | "transaction" | "clock";
  /** The transaction of the trigger (`null` for the clock). */
  t: number | null;
  /** The triggering event (`null` for the clock and event-less transactions). */
  event: EventRow | null;
}

/** A saved answer: the query as saved, its last result, and its freshness bookkeeping. */
export interface SavedAnswer {
  name: string;
  language: "sparql" | "cypher";
  text: string;
  params: Record<string, unknown>;
  view: { kind: string; tx?: number; instant?: number; validAt?: number };
  /** The `@vocab` at save time; refreshes reuse it. */
  vocab: string | null;
  prefixes: Array<[string, string]>;
  /** The last successful result, shaped like a live `sparql` or `cypher` call. */
  result: SparqlResult | CypherResult;
  /** The statements the result cited (SPARQL SELECT provenance). */
  dependencies: number[];
  coverage: CoverageReason[];
  /** The last transaction the result reflects. */
  checkpoint: number;
  /** Events up to this transaction have been processed. */
  cursor: number;
  evaluatedAt: number;
  revision: number;
  status: AnswerStatus;
  invalidation: Invalidation | null;
  /** The error of the last failed refresh, until one succeeds. */
  error: string | null;
}

/** A time reference for `Database.asOf`. */
export type TimeRef = { tx: number } | { instant: Date | number | string } | { tag: string };

type ViewJson = { kind: string; tx?: number; instant?: number | string; tag?: string; validAt?: number | string };

/** A moment for checkpoints: a transaction number, `"now"`, or a tag name. */
export type TxRefInput = number | string;

/** A live tag (`Database.tags`): `name` names transaction `t`, written by `taggedIn`. */
export interface TagInfo {
  name: string;
  t: number;
  taggedIn: number;
  eid: number;
}

/** Who a file is: its UUID and, in a fork, the record of its parent. */
export interface Identity {
  uuid: string;
  createdInstant: number;
  parent: null | {
    uuid: string;
    forkT: number;
    baseT: number;
    hwStmt: number;
    hwNode: number;
    hwBnode: number;
  };
}

/** The state of a fork as its parent knows it. */
export type ForkState = "active" | "pending" | "merged" | "rebased" | "expired" | "discarded";

/** One fork in `Database.forks()`. */
export interface ForkEntry {
  uuid: string;
  label: string | null;
  recordedIn: number;
  at: number | null;
  expires: number | null;
  mergedBack: number | null;
  discardedAt?: number | null;
  rebasedInto?: string | null;
  rebasedT?: number | null;
  rebasedAt?: number | null;
  state: ForkState;
}

/** Options of `Database.fork`. */
export interface ForkOptions {
  /** 1-64 of letters, digits, `.`, `_`, `-`; not starting with a dot. */
  label?: string;
  /** Milliseconds until the fork is listed as expired. */
  expiresInMs?: number;
  /** Start from this tag or transaction. */
  at?: TxRefInput;
  /** `"clone"` fails instead of copying in full. */
  copy?: "auto" | "clone" | "full";
  timeoutMs?: number;
}

/** What `Database.fork` made. */
export interface ForkInfo {
  uuid: string;
  path: string;
  forkT: number;
  baseT: number;
  recordedIn: number;
  copyMethod: "clone" | "full";
}

/** How far a fork and its parent have moved apart. */
export interface ForkStatus {
  ahead: number;
  behind: number;
  declined: string | null;
  stranded: number;
}

/** Conflict handling strategy for merge-back: the engine's wire names. */
export type OnConflict = "keep_both" | "prefer_parent" | "prefer_child";

/** How child derivations are handled during merge-back. */
export type DerivedMode = "carry" | "skip";

/** Filter selecting a subset of child statements to merge back. */
export interface MergeFilter {
  graphs?: string[];
  predicates?: string[];
}

/** Policy defining when a merge-back is clean enough to apply automatically. */
export interface MergePolicy {
  autoApply?: boolean;
  scopeGraphs?: string[];
  scopePredicates?: string[];
  maxChanges?: number;
  maxBehind?: number;
  maxCorrections?: number;
}

/** A change set: the changes of one peer, as `tiramemsu-changeset/1` JSON (`Database.exportChanges`). */
export interface ChangeSet {
  format: "tiramemsu-changeset/1";
  source: string;
  origin: number;
  sinceT: number;
  toT: number;
  origins: { n: number; uuid: string; label?: string }[];
  statements: Record<string, unknown>[];
  retractions: { id: string; kind: string }[];
}

/** Options for `Database.exportChanges`. */
export interface ExportChangesOptions {
  /** Export transactions after this one (default: since the last export to `peer`, else all). */
  since?: number;
  /** The receiving peer's UUID: its own assertions are not sent back. */
  peer?: string;
  /** Keep only statements in these graphs, with everything they reference. */
  graphs?: string[];
  /** Keep only statements with these predicates, with everything they reference. */
  predicates?: string[];
  /** Carry the metadata of the origin transactions (default true). */
  metadata?: boolean;
}

/** What a merge did, or would do. Ids are statement IRIs (`urn:tiramemsu:stmt:2.7` for a foreign one). */
export interface MergeReport {
  source: string;
  inserted: string[];
  unchanged: number;
  retracted: { id: string; kind: string }[];
  cascaded: string[];
  lateArrivals: string[];
  retractsLocal: string[];
  registered: { n: number; uuid: string }[];
  receivedToT: number;
}

/** The result of `Database.previewMerge`. */
export interface MergePreview {
  wouldCommit: boolean;
  failure: { code: string; message: string } | null;
  violations: number;
  merge: MergeReport | null;
  scope: { basis: number; t: number; instant: number };
}

/** Options for `Database.previewMerge` and `Database.merge`. */
export interface MergeChangesOptions {
  /** Fail with `MergeRefused` when more of this file's own statements would be retracted. */
  maxRetractsLocal?: number;
}

/** Options for `Database.previewMergeBack` and `Database.mergeBack`. */
export interface MergeBackOptions {
  onConflict?: OnConflict;
  derived?: DerivedMode;
  tagBefore?: string | boolean | null;
  through?: number;
  expect?: string;
  allowExpired?: boolean;
  filter?: MergeFilter;
  policy?: MergePolicy;
  limit?: number;
}

/** One statement inserted or matched during merge-back. */
export interface MergedStatement {
  childEid: number;
  parentEid: number;
  s: Term;
  p: string;
  o: Term;
  validFrom: number | null;
  validTo: number | null;
}

/** One statement retracted during merge-back. */
export interface RetractedStatement {
  eid: number;
  kind: string;
  s: Term;
  p: string;
  o: Term;
}

/** One conflict recorded during merge-back. */
export interface MergeConflict {
  kind: string;
  predicate: string;
  subject: Term | null;
  parentEids: number[];
  childEid: number;
  mappedEid: number | null;
  inheritedEid: number | null;
  resolved: boolean;
}

/** Reason why a merge-back requires human review under the policy. */
export interface ReviewReason {
  kind: string;
  count: number;
}

/** Report returned by `previewMergeBack`, `mergeBack`, and `mergeBackIfClean`. */
export interface MergeBackReport {
  fork: string;
  from: number;
  through: number;
  mergeT: number | null;
  tag: string | null;
  inserted: MergedStatement[];
  insertedTotal: number;
  existing: MergedStatement[];
  existingTotal: number;
  retracted: RetractedStatement[];
  retractedTotal: number;
  alreadyRetracted: number[];
  alreadyRetractedTotal: number;
  cascaded: number[];
  cascadedTotal: number;
  layersLost: number[];
  layersLostTotal: number;
  lateArrivals: MergedStatement[];
  lateArrivalsTotal: number;
  conflicts: MergeConflict[];
  conflictsTotal: number;
  failures: string[];
  failuresTotal: number;
  skipped: {
    tags: number;
    txMetadata: number;
    derivations: number;
    lineage: number;
  };
  unembedded: Array<{ eid: number; model: string }>;
  unembeddedTotal: number;
  digest: string;
  reviewReasons: ReviewReason[];
  clean: boolean;
  applied: boolean;
  needsReview: boolean;
  approval: string | null;
  byPredicate: Record<string, number>;
  byGraph: Record<string, number>;
}

/** One pending merge-back request in `Database.mergeRequests()`. */
export interface MergeRequest {
  fork: string;
  label: string | null;
  digest: string;
  through: number;
  note: string | null;
  reviewReasons: ReviewReason[];
  requestedIn: number;
  requestedAt: number;
  stale: boolean;
}

/** One row from `Database.mergeSource(eid)`. */
export interface MergeSourceEntry {
  eid: number | null;
  mergeT: number;
  op: string;
  fork: string;
  childEid: number | null;
  childT: number;
  childInstant: number;
}

/** Report returned by `previewUndoMergeBack` and `undoMergeBack`. */
export interface UndoMergeReport {
  fork: string;
  mergeT: number;
  undoT: number | null;
  retracted: number[];
  retractedTotal: number;
  cascaded: number[];
  cascadedTotal: number;
  restored: Array<{ originalEid: number; restoredEid: number }>;
  restoredTotal: number;
  notRestored: Array<{ originalEid: number; reason: string }>;
  notRestoredTotal: number;
}

/** Options for `Database.previewRebase` and `Database.rebase`. */
export interface RebaseOptions {
  onConflict?: OnConflict;
  derived?: DerivedMode;
  copy?: "auto" | "clone" | "full";
  timeoutMs?: number;
  allowExpired?: boolean;
  label?: string;
  limit?: number;
}

/** One id mapping entry returned by `Database.rebase`. */
export interface RebaseMapEntry {
  fork: string;
  kind: string;
  oldId: number;
  newId: number;
  oldIri: string | null;
  newIri: string | null;
}

/** Report returned by `previewRebase` and `rebase`. */
export interface RebaseReport {
  oldFork: string;
  newFork: string | null;
  path: string | null;
  forkT: number;
  oldThrough: number;
  copyMethod: "clone" | "full";
  applied: boolean;
  inserted: Array<{
    oldEid: number;
    newEid: number;
    s: Term;
    p: string;
    o: Term;
    validFrom: number | null;
    validTo: number | null;
  }>;
  insertedTotal: number;
  existing: Array<{
    oldEid: number;
    newEid: number;
    s: Term;
    p: string;
    o: Term;
    validFrom: number | null;
    validTo: number | null;
  }>;
  existingTotal: number;
  retracted: RetractedStatement[];
  retractedTotal: number;
  alreadyRetracted: number[];
  alreadyRetractedTotal: number;
  cascaded: number[];
  cascadedTotal: number;
  layersLost: number[];
  layersLostTotal: number;
  lateArrivals: Array<{
    oldEid: number;
    newEid: number;
    s: Term;
    p: string;
    o: Term;
    validFrom: number | null;
    validTo: number | null;
  }>;
  lateArrivalsTotal: number;
  conflicts: MergeConflict[];
  conflictsTotal: number;
  failures: string[];
  failuresTotal: number;
  skipped: {
    tags: number;
    txMetadata: number;
    derivations: number;
    lineage: number;
  };
  unembedded: Array<{ eid: number; model: string }>;
  unembeddedTotal: number;
  idMap: RebaseMapEntry[];
  idMapTotal: number;
  byPredicate: Record<string, number>;
  byGraph: Record<string, number>;
}

/** Options of `Database.discardFork`. */
export interface DiscardForkOptions {
  deleteFile?: boolean;
  /** Where the fork's file is; required with `deleteFile`. */
  path?: string;
  force?: boolean;
}

/** One statement of a `DiffReport`. */
export interface DiffEntry {
  eid: number;
  s: Term;
  p: Term;
  o: Term;
  validFrom: number | null;
  validTo: number | null;
  tAdd: number;
  tRet: number | null;
  retKind: string | null;
}

/** Options of `Database.diff`. */
export interface DiffOptions {
  /** Compare by content; a revert then shows as no change. */
  byContent?: boolean;
  /** Also list statements asserted and retracted inside the range. */
  includeTransient?: boolean;
  /** Also list tags, transaction metadata and restored-from links. */
  includeBookkeeping?: boolean;
  /** At most this many statements; `complete` is false when cut. */
  limit?: number;
}

/** The net change between two moments (`Database.diff`). */
export interface DiffReport {
  from: number;
  to: number;
  added: DiffEntry[];
  removed: DiffEntry[];
  superseded: Array<{ removed: number; added: number }>;
  transient: DiffEntry[];
  complete: boolean;
}

/** What a revert did (the result of a `revertTo` op, or `RevertPreview.report`). */
export interface RevertReport {
  t: number;
  target: number;
  retracted: number[];
  restored: Array<{ from: number; to: number }>;
  erased: number[];
}

/** The result of `Database.previewRevert`: a dry-run revert, nothing committed. */
export interface RevertPreview {
  wouldCommit: boolean;
  report: RevertReport | null;
  failure: { code: string; message: string } | null;
}

// ---- N3 reasoning ----------------------------------------------------------

/** A rule set: an IRI as a plain string, or a term. */
export type RuleSetInput = string | TermInput;

/** The statements a reasoning run loads: everything, named graphs, or seeds with hops. */
export type ReasonScope =
  | "all"
  | { graphs: TermInput[] }
  | { seeds: { nodes: TermInput[]; hops?: number } };

/** The reasoner's limits for each run. */
export interface ReasonLimits {
  maxIterations?: number;
  maxMatchSteps?: number;
  maxBackwardDepth?: number;
  maxTermBytes?: number;
}

/** Options shared by `reason` and `materialize`. */
export interface ReasonScopeOptions {
  /** The statements loaded (default: the whole view). */
  scope?: ReasonScope;
  /** The valid-time window conclusions are reported in (default: unbounded). */
  window?: { from?: Date | number | string; to?: Date | number | string };
  /** The most valid-time segments a run reasons over (default 1024). */
  maxSegments?: number;
  limits?: ReasonLimits;
}

/** Options for `View.reason`: exactly one of `rules` (N3 text) and `ruleSet`. */
export interface ReasonOptions extends ReasonScopeOptions {
  rules?: string;
  ruleSet?: RuleSetInput;
  /** `pointwise` (default) respects valid time; `atemporal` ignores it. */
  time?: "pointwise" | "atemporal";
  /** Add the reasoner's N3 proof text. */
  proofN3?: boolean;
}

/** A conclusion term: a stored term, or a node the rule invented, a list or a formula. */
export type ConclusionTerm =
  | Term
  | { blank: string }
  | { list: ConclusionTerm[] }
  | { formula: string };

/** A premise of a conclusion: a loaded statement or an earlier conclusion (by index). */
export type Premise = { eid: number } | { conclusion: number };

/** One conclusion with the valid time it holds over and its proof. */
export interface Conclusion {
  s: ConclusionTerm;
  p: ConclusionTerm;
  o: ConclusionTerm;
  validFrom: number | null;
  validTo: number | null;
  proof: { ruleSet: Term | null; rule: number; premises: Premise[] };
}

/** The result of `View.reason`. */
export interface ReasonResult {
  conclusions: Conclusion[];
  /** The view's transaction number. */
  t: number;
  /** The pinned clock (epoch ms). */
  now: number;
  loaded: number;
  pruned: boolean;
  segments: number;
  status: "complete" | "incomplete";
  /** The limits reached when incomplete (`segments`, `iterations`, ...). */
  limits: string[];
  errors: string[];
  contradiction: { rule: number; instance: string[]; validFrom: number | null; validTo: number | null } | null;
  ruleSet: Term | null;
  ruleSetStatement: number | null;
  proofN3: string | null;
}

/** A stored rule set as a view sees it (`View.ruleSetInfo`). */
export interface RuleSetInfo {
  ruleSet: Term;
  statement: number;
  text: string;
  rules: number;
  monotonicity:
    | { kind: "monotonic" }
    | { kind: "nonMonotonic" | "clockDependent" | "untracedPremises"; rule: number; builtin: string };
  predicates: string[];
  variablePredicate: boolean;
}

/** Options for `Database.materialize`. */
export interface MaterializeOptions extends ReasonScopeOptions {
  /** Refuse to write when the run is incomplete. */
  requireComplete?: boolean;
  /** Report what would be written and write nothing. */
  dryRun?: boolean;
  budget?: QueryBudget;
}

/** The result of `Database.materialize`. */
export interface MaterializeReport {
  ruleSet: Term;
  rulesStatement: number;
  /** The transaction the reasoning snapshot was taken at. */
  reasonedAt: number;
  /** The commit, or `null` when nothing was written. */
  report: Omit<Report, "results" | "refs"> | null;
  derived: number[];
  existing: number[];
  widened: Array<{ old: number; new: number }>;
  skolems: Term[];
  staleSupport: Conclusion[];
  /** Conclusions skipped because a term cannot be stored (a list, a formula, a literal subject, ...). */
  unstorable: Conclusion[];
  status: "complete" | "incomplete";
  limits: string[];
  dryRun: boolean;
}

/** Options for `Database.materializeProgram`. */
export interface MaterializeProgramOptions {
  /** The statements loaded (default: the whole view). */
  scope?: ReasonScope;
  /** The valid-time window conclusions are derived in (default: unbounded). */
  window?: { from?: Date | number | string; to?: Date | number | string };
  limits?: DatalogLimits;
  /** Refuse to write when the run is incomplete. */
  requireComplete?: boolean;
  /** Report what would be written and write nothing. */
  dryRun?: boolean;
  budget?: QueryBudget;
}

/** A conclusion of `Database.materializeProgram` (an unstorable or stale-support one). */
export type MaterializedConclusion = DatalogConclusion;

/** The result of `Database.materializeProgram`. */
export interface MaterializeProgramReport {
  program: Term;
  programStatement: number;
  /** The transaction the Datalog snapshot was taken at. */
  reasonedAt: number;
  /** The commit, or `null` when nothing was written. */
  report: Omit<Report, "results" | "refs"> | null;
  derived: number[];
  existing: number[];
  widened: Array<{ old: number; new: number }>;
  /** Derived statements whose support changed and were re-linked. */
  reconciled: number[];
  skolems: Term[];
  /** Conclusions whose support is stale. */
  staleSupport: MaterializedConclusion[];
  /** Conclusions skipped because a term cannot be stored. */
  unstorable: MaterializedConclusion[];
  /** Predicates whose rules read what the run writes; run again after those writes. */
  needsRerunAfterWrites: string[];
  status: "complete" | "incomplete";
  limits: string[];
  dryRun: boolean;
}

function ruleSetJson(rs: RuleSetInput): unknown {
  return typeof rs === "string" ? rs : toJson(rs);
}

function scopeArgs(args: Record<string, unknown>, opts?: ReasonScopeOptions): Record<string, unknown> {
  if (!opts) return args;
  const s = opts.scope;
  if (s !== undefined) {
    if (s === "all") args.scope = "all";
    else if ("graphs" in s) args.scope = { graphs: s.graphs.map(toJson) };
    else args.scope = { seeds: { nodes: s.seeds.nodes.map(toJson), hops: s.seeds.hops } };
  }
  if (opts.window) {
    const w: Record<string, unknown> = {};
    if (opts.window.from !== undefined) w.from = timeArg(opts.window.from);
    if (opts.window.to !== undefined) w.to = timeArg(opts.window.to);
    args.window = w;
  }
  if (opts.maxSegments !== undefined) args.maxSegments = opts.maxSegments;
  if (opts.limits) args.limits = opts.limits;
  return args;
}

function conclusionTerm(j: unknown): ConclusionTerm {
  if (j !== null && typeof j === "object") {
    if ("list" in j) return { list: (j as { list: unknown[] }).list.map(conclusionTerm) };
    if ("blank" in j || "formula" in j) return j as ConclusionTerm;
  }
  return fromJson(j);
}

function decodeConclusion(c: Record<string, unknown>): Conclusion {
  const proof = c.proof as { ruleSet: unknown; rule: number; premises: Premise[] };
  return {
    ...(c as unknown as Conclusion),
    s: conclusionTerm(c.s),
    p: conclusionTerm(c.p),
    o: conclusionTerm(c.o),
    proof: { ...proof, ruleSet: proof.ruleSet === null ? null : fromJson(proof.ruleSet) },
  };
}

// ---- Datalog ---------------------------------------------------------------

/** A program node: an IRI as a plain string, or a term. */
export type ProgramInput = string | TermInput;

/** Names a program: exactly one of `program` (Datalog text) and `stored` (a program node). */
export interface DatalogProgramOptions {
  program?: string;
  /** A program stored with `Tx.storeProgram`. */
  stored?: ProgramInput;
}

/** The engine's limits for each run. */
export interface DatalogLimits {
  maxIterations?: number;
  maxFacts?: number;
  maxFragments?: number;
  maxNewValues?: number;
}

/** Options shared by every Datalog read. */
export interface DatalogRunOptions extends DatalogProgramOptions {
  /** The statements loaded (default: the whole view). */
  scope?: ReasonScope;
  /** The valid-time window results are reported in (default: unbounded). */
  window?: { from?: Date | number | string; to?: Date | number | string };
  /** `pointwise` (default) respects valid time; `atemporal` ignores it. */
  time?: "pointwise" | "atemporal";
  limits?: DatalogLimits;
  /** Rewrite for the goal's bound arguments (default true). */
  demand?: boolean;
  /** Add a derivation to every row, conclusion and fact. */
  proof?: boolean;
  /** How stored atoms are read: `auto` (default), `probe` or `load`. */
  access?: "auto" | "probe" | "load";
  /** The relation size from which a rule's matches run in parallel. */
  parallelThreshold?: number;
  /** Fail with `DatalogIncomplete` instead of returning a partial result. */
  requireComplete?: boolean;
}

/** Options for `View.datalog` and `View.explainDatalog`. */
export interface DatalogOptions extends DatalogRunOptions {
  /** A goal body, e.g. `reports(v:alice, X)` (default: the program's `?-` goal). */
  goal?: string;
}

/** Options for `View.datalogReason`. */
export interface DatalogReasonOptions extends DatalogRunOptions {
  /** Also return the facts of plain-named relations. */
  includeRelations?: boolean;
}

/** Options for `View.check`. */
export interface CheckOptions extends DatalogRunOptions {
  /** Check only the constraints with these names (default: all). */
  only?: string[];
}

/** A result term: a stored term, or a node a rule invented. */
export type DatalogTerm = Term | { invented: number };

/** A valid interval (epoch ms; `null` is unbounded). */
export interface DatalogInterval {
  from: number | null;
  to: number | null;
}

/** A premise of a derivation: a loaded statement or a derived fact (by index into `facts`). */
export type DatalogPremise = { eid: number } | { fact: number };

/** A derivation: the rule (by index) and its premises. */
export interface DatalogProof {
  rule: number;
  premises: DatalogPremise[];
}

/** A derived fact with the valid time it holds over. */
export interface DatalogFact {
  relation: string;
  args: DatalogTerm[];
  valid: DatalogInterval[];
  proof: DatalogProof | null;
}

/** One answer of a goal: the column values and when they hold. */
export interface DatalogRow {
  values: DatalogTerm[];
  valid: DatalogInterval[];
  /** With `proof`: one derivation per interval. */
  proof?: Array<{ valid: DatalogInterval; proof: DatalogProof }>;
}

/** The result of `View.datalog`. */
export interface DatalogResult {
  /** The goal's named variables. */
  columns: string[];
  rows: DatalogRow[];
  /** Derived facts the proofs reference. */
  facts: DatalogFact[];
  /** The view's transaction number. */
  t: number;
  /** The pinned clock (epoch ms). */
  now: number;
  strata: number;
  derived: number;
  /** The stored predicates read. */
  predicates: string[];
  pruned: boolean;
  /** Whether demand rewriting applied (`null` when it did not), and why parts ran in full. */
  demand: string[] | null;
  status: "complete" | "incomplete";
  /** The limits reached when incomplete. */
  limits: string[];
  program: Term | null;
  programStatement: number | null;
}

/** One conclusion of `View.datalogReason`: a triple with one maximal interval. */
export interface DatalogConclusion {
  s: DatalogTerm;
  p: Term;
  o: DatalogTerm;
  validFrom: number | null;
  validTo: number | null;
  proof: DatalogProof | null;
}

/** The result of `View.datalogReason`. */
export interface DatalogReasonResult {
  /** The conclusions not among the stored statements. */
  conclusions: DatalogConclusion[];
  /** With `includeRelations`: the facts of plain-named relations. */
  relations: DatalogFact[];
  facts: DatalogFact[];
  t: number;
  now: number;
  predicates: string[];
  status: "complete" | "incomplete";
  limits: string[];
  program: Term | null;
  programStatement: number | null;
}

/** What a program is (`View.programInfo`). */
export interface ProgramInfo {
  program: Term | null;
  statement: number | null;
  text: string;
  rules: number;
  goals: number;
  constraints: Array<{ name: string; severity: "warn" | "error" }>;
  strata: Array<{ relations: string[]; recursive: boolean; monotonic: boolean }>;
  predicates: string[];
  variablePredicate: boolean;
  metricRecursion: boolean;
  inventionRecursion: boolean;
}

/** A run's plan and result (`View.explainDatalog`). */
export interface DatalogExplain {
  /** The plan, per stratum and rule, with access choices. */
  plan: string[];
  result: DatalogResult;
}

/** One violation of a constraint: the body's bindings, the statements used and when it holds. */
export interface Violation {
  bindings: Record<string, DatalogTerm>;
  eids: number[];
  valid: DatalogInterval[];
}

/** A violation of an enforced program's constraint, found when a transaction commits. */
export interface ConstraintViolation extends Violation {
  /** The program node's IRI or label. */
  program: string;
  constraint: string;
  severity: "warn" | "error";
}

function decodeBindings(b: unknown): Record<string, DatalogTerm> {
  return Object.fromEntries(
    Object.entries(b as Record<string, unknown>).map(([k, t]) => [k, datalogTerm(t)]),
  );
}

function decodeConstraintViolation(v: Record<string, unknown>): ConstraintViolation {
  return { ...(v as unknown as ConstraintViolation), bindings: decodeBindings(v.bindings) };
}

/** Decodes the bindings of a report's constraint violations. */
function decodeReport<R extends Report>(r: R): R {
  if (Array.isArray(r.constraintViolations)) {
    r.constraintViolations = (r.constraintViolations as unknown as Array<Record<string, unknown>>).map(
      decodeConstraintViolation,
    );
  }
  return r;
}

/** The result of `View.check`. */
export interface CheckResult {
  /** The violated constraints, in program order. */
  violated: Array<{ name: string; severity: "warn" | "error"; violations: Violation[] }>;
  /** The constraints evaluated. */
  checked: string[];
  t: number;
  now: number;
  status: "complete" | "incomplete";
  limits: string[];
}

function programJson(p: ProgramInput): unknown {
  return typeof p === "string" ? p : toJson(p);
}

function programArgs(args: Record<string, unknown>, opts: DatalogProgramOptions): Record<string, unknown> {
  if (opts.program !== undefined) args.program = opts.program;
  if (opts.stored !== undefined) args.stored = programJson(opts.stored);
  return args;
}

function datalogArgs(args: Record<string, unknown>, opts: DatalogRunOptions): Record<string, unknown> {
  programArgs(scopeArgs(args, { scope: opts.scope, window: opts.window }), opts);
  if (opts.time !== undefined) args.time = opts.time;
  if (opts.limits) args.limits = opts.limits;
  if (opts.demand !== undefined) args.demand = opts.demand;
  if (opts.proof) args.proof = true;
  if (opts.access !== undefined) args.access = opts.access;
  if (opts.parallelThreshold !== undefined) args.parallelThreshold = opts.parallelThreshold;
  if (opts.requireComplete) args.requireComplete = true;
  return args;
}

function datalogTerm(j: unknown): DatalogTerm {
  if (j !== null && typeof j === "object" && "invented" in j) return j as { invented: number };
  return fromJson(j);
}

function decodeFact(f: Record<string, unknown>): DatalogFact {
  return { ...(f as unknown as DatalogFact), args: (f.args as unknown[]).map(datalogTerm) };
}

function decodeDatalogResult(r: Record<string, unknown>): DatalogResult {
  return {
    ...(r as unknown as DatalogResult),
    rows: (r.rows as Array<Record<string, unknown>>).map((row) => ({
      ...(row as unknown as DatalogRow),
      values: (row.values as unknown[]).map(datalogTerm),
    })),
    facts: (r.facts as Array<Record<string, unknown>>).map(decodeFact),
    program: r.program === null ? null : fromJson(r.program),
  };
}

/**
 * An immutable view of the database at a point in transaction time, optionally
 * filtered by valid time. All queries run through a view.
 */
export class View {
  /** @internal */ constructor(
    private readonly _db: NativeInstance,
    private readonly _view: ViewJson,
    private readonly _budget?: QueryBudget,
  ) {}

  /** Returns a new View narrowed to facts valid at `t`. */
  validAt(t: Date | number | string): View {
    return new View(this._db, { ...this._view, validAt: timeArg(t) }, this._budget);
  }

  /**
   * Returns the same view with every call through it bounded by `budget`: each call
   * (`sparql`, `cypher`, `triples`, `path`, ...) is one operation with its own deadline
   * and its own row and byte budget.
   */
  withBudget(budget: QueryBudget): View {
    return new View(this._db, this._view, budget);
  }

  /** @internal The view descriptor (saved answers store it). */
  _descriptor(): ViewJson {
    return this._view;
  }

  /** @internal The view (and budget) every read sends. */
  private _base(): Record<string, unknown> {
    return this._budget ? { view: this._view, budget: this._budget } : { view: this._view };
  }

  /**
   * SPARQL query (SELECT, ASK, CONSTRUCT, DESCRIBE, or UPDATE). With `provenance`, a SELECT
   * result also lists the statements that produced each row; with `queryOnly`, an update
   * fails with code `Unsupported` before anything runs. `params` gives the start
   * instants of `SERVICE <urn:tiramemsu:tm:timeRespecting/$name>` scopes; with
   * `pathCompleteness`, a SELECT result reports how completely its paths were evaluated.
   */
  sparql(
    text: string,
    opts?: {
      provenance?: boolean;
      queryOnly?: boolean;
      params?: Record<string, Date | number | string>;
      pathCompleteness?: boolean;
    },
  ): SparqlResult {
    const args: Record<string, unknown> = { ...this._base(), text };
    if (opts?.provenance) args.provenance = true;
    if (opts?.queryOnly) args.queryOnly = true;
    if (opts?.pathCompleteness) args.pathCompleteness = true;
    if (opts?.params) {
      args.params = Object.fromEntries(Object.entries(opts.params).map(([k, v]) => [k, timeArg(v)]));
    }
    return decodeSparql(callNative(this._db, "sparql", args) as Record<string, unknown>);
  }

  /**
   * openCypher read query. With `pathCompleteness`, the result reports how completely
   * its variable-length patterns were evaluated (`cap` when `pathMaxHops` cut one).
   */
  cypher(
    text: string,
    params?: Record<string, unknown>,
    opts?: { pathCompleteness?: boolean },
  ): CypherResult {
    const args: Record<string, unknown> = { ...this._base(), text, params };
    if (opts?.pathCompleteness) args.pathCompleteness = true;
    const r = callNative(this._db, "cypher", args) as Record<string, unknown>;
    const out: CypherResult = { columns: r.columns as string[], rows: r.rows as unknown[][] };
    if ("pathCompleteness" in r) out.pathCompleteness = r.pathCompleteness as PathCompleteness | null;
    return out;
  }

  /** Pattern match on statements; each of s, p, o is optional (absent = any). */
  triples(pattern?: { s?: TermInput; p?: TermInput; o?: TermInput }): TripleRow[] {
    const args: Record<string, unknown> = this._base();
    if (pattern?.s !== undefined) args.s = toJson(pattern.s);
    if (pattern?.p !== undefined) args.p = toJson(pattern.p);
    if (pattern?.o !== undefined) args.o = toJson(pattern.o);
    return (callNative(this._db, "triples", args) as Record<string, unknown>[]).map(decodeTriple);
  }

  /** Reachability or shortest-path search. `pathExpr` is a predicate path expression. */
  path(
    start: TermInput,
    pathExpr: string,
    opts?: PathOptions,
  ): PathRow[] {
    return (callNative(this._db, "path", this._pathArgs(start, pathExpr, opts)) as Record<string, unknown>[]).map(
      decodePathRow,
    );
  }

  /** `path` with how completely the search was evaluated (`exhaustive`, `bound` or `cap`). */
  pathReport(start: TermInput, pathExpr: string, opts?: PathOptions): PathReport {
    const args = { ...this._pathArgs(start, pathExpr, opts), completeness: true };
    const r = callNative(this._db, "path", args) as { rows: Record<string, unknown>[]; completeness: PathCompleteness };
    return { rows: r.rows.map(decodePathRow), completeness: r.completeness };
  }

  /** @internal The arguments of a `path` call. */
  private _pathArgs(start: TermInput, pathExpr: string, opts?: PathOptions): Record<string, unknown> {
    const args: Record<string, unknown> = { ...this._base(), start: toJson(start), path: pathExpr };
    if (opts?.mode) args.mode = opts.mode;
    if (opts?.maxHops !== undefined) args.maxHops = opts.maxHops;
    if (opts?.graphs) args.graphs = opts.graphs.map(toJson);
    if (opts?.capped) args.capped = true;
    const tr = opts?.timeRespecting;
    if (tr === true) args.timeRespecting = true;
    else if (tr && typeof tr === "object") {
      args.timeRespecting = tr.after !== undefined ? { after: timeArg(tr.after) } : {};
    }
    return args;
  }

  /** Events since transaction `since` (default: 0 = all). */
  events(since?: number): EventRow[] {
    return callNative(this._db, "events", { ...this._base(), since: since ?? 0 }) as EventRow[];
  }

  /** Named graphs known in this view. */
  graphs(): Term[] {
    return (callNative(this._db, "graphs", this._base()) as unknown[]).map(fromJson);
  }

  /** Statement eids that belong to graph `g`. */
  graphMembers(g: TermInput): number[] {
    return callNative(this._db, "graphMembers", { ...this._base(), graph: toJson(g) }) as number[];
  }

  /** Statements that stand on `eid` (its layers and memberships, transitively): what a retraction would cascade to. */
  dependents(eid: number | StmtTerm): number[] {
    return callNative(this._db, "dependents", { ...this._base(), eid }) as number[];
  }

  /** The statement `eid` with its layers and evidence, as `tiramemsu-bundle/1` JSON for `Tx.importBundle`. */
  bundle(eid: number | StmtTerm): Bundle {
    return callNative(this._db, "bundle", { ...this._base(), eid }) as Bundle;
  }

  /**
   * Text recall: statements of this view whose string object matches `text`, ranked by
   * lexical score, then confidence, confirmations, authors and recency, then eid. Needs the
   * text index (`OpenOptions.textIndex` or `Database.rebuildTextIndex`); throws
   * `MissingCapability` on a SQLite without FTS5 and `TextIndexUnavailable` without an index.
   */
  textSearch(text: string, opts?: TextSearchOptions): TextHit[] {
    const args: Record<string, unknown> = { ...this._base(), text };
    if (opts?.mode) args.mode = opts.mode;
    if (opts?.graphs) args.graphs = opts.graphs.map(toJson);
    if (opts?.predicates) args.predicates = opts.predicates.map(toJson);
    if (opts?.limit !== undefined) args.limit = opts.limit;
    if (opts?.confidence !== undefined) args.confidence = toJson(opts.confidence);
    return (callNative(this._db, "textSearch", args) as Array<Record<string, unknown>>).map((h) => ({
      ...(h as unknown as TextHit),
      s: fromJson(h.s),
      p: fromJson(h.p),
      o: fromJson(h.o),
    }));
  }

  /**
   * Vector recall: the statements of this view whose embedding under `model` is closest to
   * `vector`, ranked by `tiramemsu-vector-rank/1`. Exact over the statements the view selects,
   * so time travel never loses a hit; works on every SQLite build.
   */
  vectorSearch(model: ModelInput, vector: number[], opts?: VectorSearchOptions): VectorResult {
    const args: Record<string, unknown> = { ...this._base(), model: modelJson(model), vector };
    if (opts?.limit !== undefined) args.limit = opts.limit;
    if (opts?.graphs) args.graphs = opts.graphs.map(toJson);
    if (opts?.predicates) args.predicates = opts.predicates.map(toJson);
    if (opts?.prefilter !== undefined) args.prefilter = opts.prefilter;
    if (opts?.confidence !== undefined) args.confidence = toJson(opts.confidence);
    const r = callNative(this._db, "vectorSearch", args) as {
      hits: Array<Record<string, unknown>>;
      candidates: number;
      exact: boolean;
    };
    return {
      hits: r.hits.map((h) => ({
        ...(h as unknown as VectorHit),
        s: fromJson(h.s),
        p: fromJson(h.p),
        o: fromJson(h.o),
      })),
      candidates: r.candidates,
      exact: r.exact,
    };
  }

  /**
   * Hybrid recall: text and vector recall in this view fused by reciprocal rank
   * (`tiramemsu-recall-rank/1`), optionally expanded to each hit's layers and subject facts.
   */
  recall(opts: RecallOptions): RecallHit[] {
    const args: Record<string, unknown> = { ...this._base() };
    if (opts.text !== undefined) args.text = opts.text;
    if (opts.mode) args.mode = opts.mode;
    if (opts.model !== undefined) args.model = modelJson(opts.model);
    if (opts.vector !== undefined) args.vector = opts.vector;
    if (opts.limit !== undefined) args.limit = opts.limit;
    if (opts.depth !== undefined) args.depth = opts.depth;
    if (opts.expand !== undefined) args.expand = opts.expand;
    if (opts.graphs) args.graphs = opts.graphs.map(toJson);
    if (opts.predicates) args.predicates = opts.predicates.map(toJson);
    return (callNative(this._db, "recall", args) as Array<Record<string, unknown>>).map((h) => ({
      ...(h as unknown as RecallHit),
      s: fromJson(h.s),
      p: fromJson(h.p),
      o: fromJson(h.o),
    }));
  }

  /** The eids of statements in this view with no embedding under `model`: an embedding backlog. */
  unembedded(model: ModelInput, limit?: number): number[] {
    const args: Record<string, unknown> = { ...this._base(), model: modelJson(model) };
    if (limit !== undefined) args.limit = limit;
    return callNative(this._db, "unembedded", args) as number[];
  }

  /**
   * Subject/predicate pairs of this view with distinct objects whose valid intervals
   * overlap, with the attributed evidence of every value. Statements with the same object
   * support one value; nothing is scored, resolved or written. Throws `Unsupported` on the
   * history view.
   */
  conflicts(opts?: ConflictOptions): Conflict[] {
    const args: Record<string, unknown> = { ...this._base() };
    if (opts?.s !== undefined) args.s = toJson(opts.s);
    if (opts?.p !== undefined) args.p = toJson(opts.p);
    if (opts?.limit !== undefined) args.limit = opts.limit;
    if (opts?.confidence !== undefined) args.confidence = toJson(opts.confidence);
    if (opts?.source !== undefined) args.source = toJson(opts.source);
    const terms = (xs: unknown[]) => xs.map(fromJson);
    return (callNative(this._db, "conflicts", args) as Array<Record<string, unknown>>).map((c) => ({
      ...(c as unknown as Conflict),
      s: fromJson(c.s),
      p: fromJson(c.p),
      values: (c.values as Array<Record<string, unknown>>).map((v) => ({
        o: fromJson(v.o),
        statements: (v.statements as Array<Record<string, unknown>>).map((e) => ({
          ...(e as unknown as ConflictEvidence),
          authors: terms(e.authors as unknown[]),
          sources: terms(e.sources as unknown[]),
          sourceLayer: terms(e.sourceLayer as unknown[]),
        })),
      })),
    }));
  }

  /**
   * Explains SPARQL query text without running it: where each region runs (generated SQL,
   * the native path operator or the native cyclic-join operator) and why, plus the SQL and
   * SQLite's `EXPLAIN QUERY PLAN`. Throws `Unsupported` for an update.
   */
  explainSparql(text: string): Explain {
    return callNative(this._db, "explainSparql", { ...this._base(), text }) as Explain;
  }

  /** All object values for a given subject and predicate. */
  values(s: TermInput, key: TermInput): Term[] {
    return (
      callNative(this._db, "values", { ...this._base(), s: toJson(s), key: toJson(key) }) as unknown[]
    ).map(fromJson);
  }

  /**
   * The lease on `(s, key)` live at the caller's instant `at`, or null. Only a now view sees
   * leases; tiramemsu never reads a clock to judge one.
   */
  // @tg: implements:: [[openspec:volatile-state#Bindings expose volatile values and leases]]
  lease(s: TermInput, key: TermInput, at: Date | number | string): Lease | null {
    const j = callNative(this._db, "lease", {
      ...this._base(),
      s: toJson(s),
      key: toJson(key),
      at: timeArg(at),
    }) as Record<string, unknown> | null;
    return j === null ? null : decodeLease(j);
  }

  /** Every lease live at the caller's instant `at`, by `(s, key)`; empty outside a now view. */
  leases(at: Date | number | string): KeyedLease[] {
    return (callNative(this._db, "leases", { ...this._base(), at: timeArg(at) }) as Array<Record<string, unknown>>).map(
      (j) => ({ ...decodeLease(j), s: fromJson(j.s), key: fromJson(j.key) }),
    );
  }

  /**
   * Runs N3 rules (`rules` text, or a `ruleSet` stored with `Tx.storeRules`) over this view
   * and returns what follows, with proofs; writes nothing. A conclusion holds at an instant
   * only if it follows from the statements valid then; a `validAt` view reasons over one
   * snapshot, and an `asOf` view over memory (and rules) as believed then.
   */
  reason(opts: ReasonOptions): ReasonResult {
    const args = scopeArgs({ ...this._base() }, opts);
    if (opts.rules !== undefined) args.rules = opts.rules;
    if (opts.ruleSet !== undefined) args.ruleSet = ruleSetJson(opts.ruleSet);
    if (opts.time !== undefined) args.time = opts.time;
    if (opts.proofN3) args.proofN3 = true;
    const r = callNative(this._db, "reason", args) as Record<string, unknown>;
    return {
      ...(r as unknown as ReasonResult),
      conclusions: (r.conclusions as Array<Record<string, unknown>>).map(decodeConclusion),
      ruleSet: r.ruleSet === null ? null : fromJson(r.ruleSet),
    };
  }

  /** A stored rule set as this view sees it: its text, statement, rule count and classification. */
  ruleSetInfo(ruleSet: RuleSetInput): RuleSetInfo {
    const r = callNative(this._db, "ruleSetInfo", {
      ...this._base(),
      ruleSet: ruleSetJson(ruleSet),
    }) as Record<string, unknown>;
    return { ...(r as unknown as RuleSetInfo), ruleSet: fromJson(r.ruleSet) };
  }

  /**
   * Runs a Datalog program (`program` text, or a program `stored` with `Tx.storeProgram`)
   * over this view and answers `goal` (default: the program's `?-` goal); writes nothing.
   * Each row holds over the valid intervals it lists; a `validAt` view evaluates one
   * snapshot, and an `asOf` view memory (and programs) as believed then.
   */
  datalog(opts: DatalogOptions): DatalogResult {
    const args = datalogArgs({ ...this._base() }, opts);
    if (opts.goal !== undefined) args.goal = opts.goal;
    return decodeDatalogResult(callNative(this._db, "datalog", args) as Record<string, unknown>);
  }

  /** Every triple a Datalog program concludes that is not among the stored statements; writes nothing. */
  datalogReason(opts: DatalogReasonOptions): DatalogReasonResult {
    const args = datalogArgs({ ...this._base() }, opts);
    if (opts.includeRelations) args.includeRelations = true;
    const r = callNative(this._db, "datalogReason", args) as Record<string, unknown>;
    return {
      ...(r as unknown as DatalogReasonResult),
      conclusions: (r.conclusions as Array<Record<string, unknown>>).map((c) => ({
        ...(c as unknown as DatalogConclusion),
        s: datalogTerm(c.s),
        p: fromJson(c.p),
        o: datalogTerm(c.o),
      })),
      relations: (r.relations as Array<Record<string, unknown>>).map(decodeFact),
      facts: (r.facts as Array<Record<string, unknown>>).map(decodeFact),
      program: r.program === null ? null : fromJson(r.program),
    };
  }

  /** What a program is as this view sees it: its text, rules, goals, constraints and strata. */
  programInfo(program: DatalogProgramOptions): ProgramInfo {
    const r = callNative(this._db, "programInfo", programArgs({ ...this._base() }, program)) as Record<string, unknown>;
    return { ...(r as unknown as ProgramInfo), program: r.program === null ? null : fromJson(r.program) };
  }

  /** Runs a Datalog goal like `datalog` and returns its plan (strata, rules, access choices) with the result. */
  explainDatalog(opts: DatalogOptions): DatalogExplain {
    const args = datalogArgs({ ...this._base() }, opts);
    if (opts.goal !== undefined) args.goal = opts.goal;
    const r = callNative(this._db, "explainDatalog", args) as { plan: string[]; result: Record<string, unknown> };
    return { plan: r.plan, result: decodeDatalogResult(r.result) };
  }

  /**
   * Checks a program's constraints (or those named in `only`) over this view, pointwise in
   * valid time, and returns each violated one with its violations; writes nothing.
   */
  check(opts: CheckOptions): CheckResult {
    const args = datalogArgs({ ...this._base() }, opts);
    if (opts.only !== undefined) args.only = opts.only;
    const r = callNative(this._db, "check", args) as Record<string, unknown>;
    return {
      ...(r as unknown as CheckResult),
      violated: (r.violated as Array<Record<string, unknown>>).map((c) => ({
        ...(c as unknown as CheckResult["violated"][number]),
        violations: (c.violations as Array<Record<string, unknown>>).map((v) => ({
          ...(v as unknown as Violation),
          bindings: decodeBindings(v.bindings),
        })),
      })),
    };
  }
}

// ---- Transaction ---------------------------------------------------------

/** Options for assert and create. */
export interface AssertOpts {
  validFrom?: Date | number | string;
  validTo?: Date | number | string;
  onExisting?: "return" | "confirm";
}

/**
 * Bounds the seeded constraint checks of one commit; a check that exceeds it refuses the
 * transaction with `ConstraintBudgetExceeded`. Defaults come from the database.
 */
export interface ConstraintBudget {
  timeoutMs?: number;
  maxSeedRows?: number;
}

/** Options for a transaction. */
export interface TxOptions {
  dryRun?: boolean;
  maxCascade?: number;
  /** Bounds the commit-time checks of enforced constraints. */
  constraintBudget?: ConstraintBudget;
  /** Bounds the transaction; a stopped one commits nothing. */
  budget?: QueryBudget;
}

/** Splits the `budget` off transaction options into the call arguments. */
function txArgs(args: Record<string, unknown>, options?: TxOptions): Record<string, unknown> {
  if (!options) return args;
  const { budget, ...rest } = options;
  if (Object.keys(rest).length > 0) args.options = rest;
  if (budget) args.budget = budget;
  return args;
}

/** Database metadata returned by `Database.info()`. */
export interface DatabaseInfo {
  path: string;
  /** The storage backend: "sqlite" or "redb". */
  backend: "sqlite" | "redb";
  readers: number;
  pathMaxHops: number;
  importActive: boolean;
  statisticsDue: boolean;
}

/** The result of a speculate call. */
export interface SpeculateResult {
  results: unknown[];
}

/**
 * Transaction op accumulator passed to `Database.transact`. Ops are recorded but not
 * sent to the database until the callback returns; `Ref` handles resolve at commit time.
 */
export class Tx {
  /** @internal */ readonly _ops: unknown[] = [];
  private _refSeq = 0;

  private _push(op: Record<string, unknown>, named: boolean): Ref {
    const ref = new Ref(named ? `r${++this._refSeq}` : "_");
    if (named) op.as = ref._refName;
    this._ops.push(op);
    return ref;
  }

  /** Asserts (s, p, o), idempotent if already live. Returns a Ref to the statement eid. */
  assert(s: TermInput, p: TermInput, o: TermInput, opts?: AssertOpts): Ref {
    const op: Record<string, unknown> = { op: "assert", s: toJson(s), p: toJson(p), o: toJson(o) };
    if (opts?.validFrom !== undefined) op.validFrom = timeArg(opts.validFrom);
    if (opts?.validTo !== undefined) op.validTo = timeArg(opts.validTo);
    if (opts?.onExisting) op.onExisting = opts.onExisting;
    return this._push(op, true);
  }

  /** Creates a statement, failing if an identical live statement already exists. */
  create(s: TermInput, p: TermInput, o: TermInput, opts?: AssertOpts): Ref {
    const op: Record<string, unknown> = { op: "create", s: toJson(s), p: toJson(p), o: toJson(o) };
    if (opts?.validFrom !== undefined) op.validFrom = timeArg(opts.validFrom);
    if (opts?.validTo !== undefined) op.validTo = timeArg(opts.validTo);
    return this._push(op, true);
  }

  /**
   * Asserts the belief (s, p, o) as derived from every statement in `support`: the
   * statement plus one engine-owned `sys:derivedFrom` link per support. When any support
   * is retracted or superseded, the belief is retracted with it. Deriving the same content
   * from the same live supports again returns the existing statement. Returns a Ref.
   */
  derive(
    s: TermInput,
    p: TermInput,
    o: TermInput,
    support: Array<number | Ref>,
    opts?: Pick<AssertOpts, "validFrom" | "validTo">,
  ): Ref {
    const op: Record<string, unknown> = {
      op: "derive",
      s: toJson(s),
      p: toJson(p),
      o: toJson(o),
      support: support.map((e) => (isRef(e) ? { ref: (e as Ref)._refName } : e)),
    };
    if (opts?.validFrom !== undefined) op.validFrom = timeArg(opts.validFrom);
    if (opts?.validTo !== undefined) op.validTo = timeArg(opts.validTo);
    return this._push(op, true);
  }

  /**
   * Erases a data subject (crypto-shredding): destroys its sealing key, so the sealed values of
   * its sensitive predicates read as `sys:Erased` while every statement, time and history row stays.
   */
  eraseSubject(subject: TermInput): void {
    this._ops.push({ op: "eraseSubject", subject: toJson(subject) });
  }

  /** Upserts the volatile value of `(s, key)`: no statement, no history, seen only by now views. */
  // @tg: implements:: [[openspec:volatile-state#Bindings expose volatile values and leases]]
  setVolatile(s: TermInput, key: TermInput, value: TermInput): void {
    this._ops.push({ op: "setVolatile", s: toJson(s), key: toJson(key), value: toJson(value) });
  }

  /** Removes the volatile value of `(s, key)`. */
  clearVolatile(s: TermInput, key: TermInput): void {
    this._ops.push({ op: "clearVolatile", s: toJson(s), key: toJson(key) });
  }

  /**
   * Claims the lease on `(s, key)` for `holder` at the caller's instant `at` until `until`
   * (exclusive). Its `{granted, lease}` is in `report.results` after commit; a held claim writes
   * nothing. With `require`, a held claim fails the whole transaction with `LeaseHeld`.
   */
  claimLease(
    s: TermInput,
    key: TermInput,
    holder: TermInput,
    at: Date | number | string,
    until: Date | number | string,
    opts?: ClaimLeaseOpts,
  ): void {
    this._ops.push(claimLeaseOp(s, key, holder, at, until, opts));
  }

  /** Releases `holder`'s own lease on `(s, key)`, live or expired (`{released}` in the results). */
  releaseLease(s: TermInput, key: TermInput, holder: TermInput): void {
    this._ops.push({ op: "releaseLease", s: toJson(s), key: toJson(key), holder: toJson(holder) });
  }

  /** Deletes every lease not live at the caller's instant `at` (`{pruned}` in the results). */
  pruneLeases(at: Date | number | string): void {
    this._ops.push({ op: "pruneLeases", at: timeArg(at) });
  }

  /** Retracts the statement with the given eid (and cascades to its layers). */
  retract(eid: number | Ref): void {
    this._ops.push({ op: "retract", eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid });
  }

  /** Retracts all statements matching the pattern. */
  retractMatching(pattern: { s?: TermInput; p?: TermInput; o?: TermInput }): void {
    const op: Record<string, unknown> = { op: "retractMatching" };
    if (pattern.s !== undefined) op.s = toJson(pattern.s);
    if (pattern.p !== undefined) op.p = toJson(pattern.p);
    if (pattern.o !== undefined) op.o = toJson(pattern.o);
    this._ops.push(op);
  }

  /** Corrects a statement (valid interval or object), replaying its layers onto the new row. */
  supersede(
    eid: number | Ref,
    patch: { o?: TermInput; validFrom?: Date | number | string; validTo?: Date | number | string },
  ): Ref {
    const p: Record<string, unknown> = {};
    if (patch.o !== undefined) p.o = toJson(patch.o);
    if (patch.validFrom !== undefined) p.validFrom = timeArg(patch.validFrom);
    if (patch.validTo !== undefined) p.validTo = timeArg(patch.validTo);
    return this._push({
      op: "supersede",
      eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid,
      patch: p,
    }, true);
  }

  /** Records that another source confirms the statement without changing it. */
  confirm(eid: number | Ref): void {
    this._ops.push({ op: "confirm", eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid });
  }

  /**
   * Defines embedding model `model`: its dimensions, metric and encoding. The identical
   * definition again is a no-op; a different one for the same IRI throws `InvalidQuery`.
   */
  defineEmbeddingModel(model: ModelInput, dimensions: number, opts?: EmbeddingModelOptions): void {
    this._ops.push({
      op: "defineEmbeddingModel",
      model: modelJson(model),
      dimensions,
      metric: opts?.metric ?? "cosine",
      encoding: opts?.encoding ?? "f32",
    });
  }

  /**
   * Drops embedding model `model` by retracting its live definition. Stored vectors stay
   * for as-of views; dropping an undefined model is a no-op.
   */
  dropEmbeddingModel(model: ModelInput): void {
    this._ops.push({
      op: "dropEmbeddingModel",
      model: modelJson(model),
    });
  }

  /**
   * Stores the embedding of live statement `eid` under `model`. The store never computes
   * embeddings. The identical vector again is a no-op; a different one throws `EmbeddingConflict`.
   */
  setEmbedding(eid: number | Ref, model: ModelInput, vector: number[]): void {
    this._ops.push({
      op: "setEmbedding",
      eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid,
      model: modelJson(model),
      vector,
    });
  }

  /** Asserts metadata on the transaction itself (subject is the tx node). */
  meta(p: TermInput, o: TermInput): void {
    this._ops.push({ op: "meta", p: toJson(p), o: toJson(o) });
  }

  /** Upsert: assert if no live statement with `p` exists, otherwise confirm. */
  upsert(p: TermInput, o: TermInput): void {
    this._ops.push({ op: "upsert", p: toJson(p), o: toJson(o) });
  }

  /** Allocates a new anonymous node id and returns its Ref. */
  newNode(): Ref {
    return this._push({ op: "newNode" }, true);
  }

  /** Tags the statement `eid` with membership in named graph `graph`. */
  addToGraph(eid: number | Ref, graph: TermInput, opts?: Pick<AssertOpts, "onExisting">): Ref {
    return this._push({
      op: "addToGraph",
      eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid,
      graph: toJson(graph),
      ...(opts?.onExisting ? { onExisting: opts.onExisting } : {}),
    }, true);
  }

  /** Removes the membership of `eid` from `graph`. */
  removeFromGraph(eid: number | Ref, graph: TermInput): void {
    this._ops.push({
      op: "removeFromGraph",
      eid: isRef(eid) ? { ref: (eid as Ref)._refName } : eid,
      graph: toJson(graph),
    });
  }

  /** Removes all memberships from `graph`. */
  clearGraph(graph: TermInput): void {
    this._ops.push({ op: "clearGraph", graph: toJson(graph) });
  }

  /** Creates a named graph. */
  createGraph(graph: TermInput): Ref {
    return this._push({ op: "createGraph", graph: toJson(graph) }, true);
  }

  /** Drops a named graph and all its memberships. */
  dropGraph(graph: TermInput): void {
    this._ops.push({ op: "dropGraph", graph: toJson(graph) });
  }

  /**
   * Imports a bundle read with `View.bundle` (possibly from another database). The Ref names
   * the imported root statement; the op result is an `ImportedBundle`.
   */
  importBundle(bundle: Bundle): Ref {
    return this._push({ op: "importBundle", bundle }, true);
  }

  /**
   * Imports a signed bundle (`Database.signBundle`). The signature and `trustedKeys` are checked
   * before the transaction takes the writer; the signer's key id is recorded as the transaction's
   * `sys:source`. With `confirmExisting`, statements already in the memory are confirmed too.
   */
  importSignedBundle(signed: SignedBundle, opts: SignedImportOptions = {}): Ref {
    return this._push({ op: "importBundle", signed, ...opts }, true);
  }

  /**
   * Tags transaction `at` (default: the last committed one) with `name`. Names are unique
   * among live tags; the op result is `{eid}`.
   */
  tag(name: string, at?: TxRefInput): void {
    const op: Record<string, unknown> = { op: "tag", name };
    if (at !== undefined) op.at = at;
    this._ops.push(op);
  }

  /** Retracts the live tag `name`; the op result is `{t}`, the transaction it named. */
  untag(name: string): void {
    this._ops.push({ op: "untag", name });
  }

  /**
   * Makes the live statements equal in content to those at `target` (a tag, a number or
   * `"now"`), retracting and re-asserting; nothing is deleted. With `tagBefore`, the state
   * before the revert is tagged so it can be undone. The op result is a `RevertReport`.
   */
  revertTo(target: TxRefInput, opts?: { tagBefore?: string }): void {
    const op: Record<string, unknown> = { op: "revertTo", target };
    if (opts?.tagBefore !== undefined) op.tagBefore = opts.tagBefore;
    this._ops.push(op);
  }

  /**
   * Stores N3 rule text as the rule set `ruleSet`: one statement `(ruleSet n3:source "<n3>")`.
   * New text supersedes the live version (its materialized conclusions are retracted);
   * equal text returns the live statement. Text that does not parse fails the transaction
   * with `N3Parse`. Returns a Ref to the rule-set statement.
   */
  storeRules(ruleSet: RuleSetInput, n3: string): Ref {
    return this._push({ op: "storeRules", ruleSet: ruleSetJson(ruleSet), n3 }, true);
  }

  /**
   * Stores Datalog text as the program `program`: one statement `(program dl:source "<text>")`.
   * New text supersedes the live version; equal text returns the live statement. Text that
   * does not compile fails the transaction (`DatalogParse`, `DatalogUnsafe`, ...), and so
   * does a node that already holds N3 rules (`RuleLanguageConflict`). Returns a Ref to the
   * program statement.
   */
  storeProgram(program: ProgramInput, text: string): Ref {
    return this._push({ op: "storeProgram", program: programJson(program), text }, true);
  }

  /**
   * Enforces the stored program `program` (`on`, the default) or stops enforcing it
   * (`on = false`): one statement `(program dl:enforced true)`. Turning it on checks the
   * program's `error` constraints over the whole store first and fails with
   * `ConstraintViolated` when the data already violates one, or `ConstraintNotEnforceable`
   * when one cannot be checked from a transaction's delta. From then on every commit that
   * would introduce a violation is refused with `ConstraintViolated`. Returns a Ref to the
   * `dl:enforced` statement, or `null` when turning enforcement off.
   */
  enforce(program: ProgramInput, on = true): Ref | null {
    const op = { op: "enforce", program: programJson(program), on };
    if (!on) {
      this._push(op, false);
      return null;
    }
    return this._push(op, true);
  }

  /** Runs a Cypher write statement inside this transaction. */
  cypher(text: string, params?: Record<string, unknown>): void {
    this._ops.push({ op: "cypher", text, params });
  }
}

// ---- Bulk import --------------------------------------------------------

/** What a bulk import session has done so far. */
export interface ImportProgress {
  /** Chunks that committed. */
  chunks: number;
  /** Chunks that failed and were rolled back (they left no trace). */
  rejected: number;
  /** New statements committed. */
  asserted: number;
  /** Assertions that reused a live statement. */
  existing: number;
  /** Statements retracted. */
  retracted: number;
  /** Transaction number of every committed chunk. */
  txs: number[];
  /** Time spent running chunks. */
  elapsedMs: number;
  /** Time spent in the final statistics refresh. */
  maintenanceMs: number;
}

/** The result of one committed chunk: the transaction report plus the session progress. */
export interface ChunkReport extends Report {
  progress: ImportProgress;
}

/**
 * The outcome of `BulkImport.finish()`. Every chunk in `progress.txs` is committed even
 * when `maintenanceError` is set: a failed final analysis never rolls data back.
 */
export interface ImportSummary {
  progress: ImportProgress;
  analyzed: boolean;
  statisticsDue: boolean;
  maintenanceError: { code: string; message: string } | null;
}

/**
 * A bulk import session from `Database.bulkImport()`. Each chunk is one atomic
 * transaction; statistics are refreshed once by `finish()`. While the session is open,
 * other writes fail with `ImportInProgress`; reads see the last committed chunk. Always
 * end it with `finish()` or `cancel()` (use `try/finally`): the lease is held until then.
 */
export class BulkImport {
  private readonly _db: NativeInstance;
  /** The bridge session id. */
  readonly session: number;

  /** @internal */
  constructor(db: NativeInstance, session: number) {
    this._db = db;
    this.session = session;
  }

  /** Commits `fn` (or `ops`) as one chunk. A failing chunk throws and rolls back alone. */
  chunk(fn: (tx: Tx) => void, options?: TxOptions): ChunkReport;
  chunk(ops: unknown[], options?: TxOptions): ChunkReport;
  chunk(fnOrOps: ((tx: Tx) => void) | unknown[], options?: TxOptions): ChunkReport {
    let ops: unknown[];
    if (typeof fnOrOps === "function") {
      const t = new Tx();
      fnOrOps(t);
      ops = t._ops;
    } else {
      ops = fnOrOps;
    }
    return decodeReport(
      callNative(this._db, "importChunk", txArgs({ session: this.session, ops }, options)) as ChunkReport,
    );
  }

  /** The progress so far. */
  progress(): ImportProgress {
    return callNative(this._db, "importProgress", { session: this.session }) as ImportProgress;
  }

  /** Runs one full analysis, releases the lease and returns the summary. */
  finish(): ImportSummary {
    return callNative(this._db, "importFinish", { session: this.session }) as ImportSummary;
  }

  /** Ends the session without analysis; committed chunks stay and statistics are left due. */
  cancel(): ImportProgress {
    return callNative(this._db, "importCancel", { session: this.session }) as ImportProgress;
  }
}

// ---- Database -----------------------------------------------------------

/**
 * An open tiramemsu database. All operations are synchronous.
 * The underlying SQLite file is held open until the object is garbage-collected.
 */
export class Database {
  private readonly _db: NativeInstance;

  private constructor(db: NativeInstance) { this._db = db; }

  /**
   * Opens (creating if needed) the database at `path`.
   * `options` controls reader count, busy timeout and other limits.
   */
  static open(path: string, options?: OpenOptions): Database {
    const optStr =
      options && Object.keys(options).length > 0 ? JSON.stringify(options) : undefined;
    return new Database(new _native.Native(path, optStr ?? null));
  }

  /** A view of the live database (no valid-time filter). */
  now(): View { return new View(this._db, { kind: "now" }); }

  /** A view as of a past transaction number (`{tx: n}`) or wall-clock instant (`{instant: ...}`). */
  asOf(ref: TimeRef): View {
    if ("tx" in ref) return new View(this._db, { kind: "asOf", tx: ref.tx });
    if ("tag" in ref) return new View(this._db, { kind: "asOf", tag: ref.tag });
    return new View(this._db, { kind: "asOf", instant: timeArg(ref.instant) });
  }

  /** A view of all statements ever, including retracted ones. */
  history(): View { return new View(this._db, { kind: "history" }); }

  /** Runs `fn` (or applies `ops`) as one atomic transaction. */
  transact(fn: (tx: Tx) => void, options?: TxOptions): Report;
  transact(ops: unknown[], options?: TxOptions): Report;
  transact(fnOrOps: ((tx: Tx) => void) | unknown[], options?: TxOptions): Report {
    let ops: unknown[];
    if (typeof fnOrOps === "function") {
      const t = new Tx();
      fnOrOps(t);
      ops = t._ops;
    } else {
      ops = fnOrOps;
    }
    return decodeReport(callNative(this._db, "transact", txArgs({ ops }, options)) as Report);
  }

  /**
   * Claims a lease in its own transaction and returns the outcome: granted with the caller's
   * lease, or held with the live holder's. Instants are the caller's (epoch ms, RFC 3339 or Date).
   */
  claimLease(
    s: TermInput,
    key: TermInput,
    holder: TermInput,
    at: Date | number | string,
    until: Date | number | string,
    opts?: ClaimLeaseOpts,
  ): LeaseClaimResult {
    // always a required claim: a held one aborts its transaction and leaves nothing behind
    try {
      const r = callNative(this._db, "transact", {
        ops: [claimLeaseOp(s, key, holder, at, until, { require: true })],
      }) as { results: Array<{ granted: boolean; lease: Record<string, unknown> }> };
      return { granted: r.results[0].granted, lease: decodeLease(r.results[0].lease) };
    } catch (e) {
      if (opts?.require || !(e instanceof TiramemsuError) || e.code !== "LeaseHeld") throw e;
      return {
        granted: false,
        lease: { holder: e.holder as Term, claimedAt: e.claimedAt as number, expiresAt: e.expiresAt as number },
      };
    }
  }

  /** A Cypher statement that may write, executed as one transaction. */
  cypherWrite(text: string, params?: Record<string, unknown>, options?: TxOptions): unknown {
    const args: Record<string, unknown> = { text };
    if (params) args.params = params;
    return callNative(this._db, "cypherWrite", txArgs(args, options));
  }

  /**
   * Cancels the call running with `budget.cancelKey === key` (or the next one to start
   * with it). Returns whether a running call held the key. Use a fresh key per call.
   */
  cancel(key: string): boolean {
    return (callNative(this._db, "cancel", { key }) as { running: boolean }).running;
  }

  /**
   * Hypothetically applies `fn`, runs `queries` on the result, and discards the changes.
   * Equivalent to a dry-run + read in one round trip.
   */
  speculate(
    fn: (tx: Tx) => void,
    queries: Array<{ op: string } & Record<string, unknown>>,
  ): SpeculateResult {
    const t = new Tx();
    fn(t);
    return callNative(this._db, "with", { ops: t._ops, queries }) as SpeculateResult;
  }

  /**
   * Starts a bulk import session: chunked atomic writes with planner statistics refreshed
   * once at `finish()`. Throws `ImportInProgress` while another session is open.
   */
  bulkImport(): BulkImport {
    const r = callNative(this._db, "importBegin", {}) as { session: number };
    return new BulkImport(this._db, r.session);
  }

  /**
   * Drops and rebuilds the derived text index from every statement (history is untouched)
   * and returns the number of indexed string values. Also builds a missing index.
   */
  rebuildTextIndex(): number {
    return (callNative(this._db, "rebuildTextIndex", {}) as { values: number }).values;
  }

  /** Builds the text index unless it is current; returns whether it built the whole index. */
  enableTextIndex(): boolean {
    return (callNative(this._db, "enableTextIndex", {}) as { built: boolean }).built;
  }

  /**
   * Runs a query and saves its answer under `name` (replacing one of that name): the
   * text, parameters and view as given, the current `@vocab` and prefixes, the result,
   * the statements it cited, and why they do not prove freshness (`coverage`).
   */
  saveAnswer(name: string, query: SavedQueryInput, budget?: QueryBudget): SavedAnswer {
    const args: Record<string, unknown> = { name, text: query.text };
    if (query.language) args.language = query.language;
    if (query.params) args.params = query.params;
    if (query.view) args.view = query.view._descriptor();
    if (budget) args.budget = budget;
    return callNative(this._db, "saveAnswer", args) as SavedAnswer;
  }

  /** The saved answer `name` as stored, or `null`. Call `checkSavedAnswers` first for current marks. */
  savedAnswer(name: string): SavedAnswer | null {
    return callNative(this._db, "savedAnswer", { name }) as SavedAnswer | null;
  }

  /** Every saved answer, by name. */
  savedAnswers(): SavedAnswer[] {
    return callNative(this._db, "savedAnswers", {}) as SavedAnswer[];
  }

  /**
   * Processes the events since each answer's cursor and returns the new invalidations:
   * a retracted cited statement makes an answer `stale`; any other later transaction
   * under a mutable view makes it `recheck`. Idempotent: nothing is reported twice.
   */
  checkSavedAnswers(): Invalidation[] {
    return callNative(this._db, "checkSavedAnswers", {}) as Invalidation[];
  }

  /**
   * Re-runs a saved answer with its stored query, view and settings. Only success clears
   * its mark and advances its checkpoint; a failure throws and leaves it as it was.
   */
  refreshAnswer(name: string, budget?: QueryBudget): SavedAnswer {
    const args: Record<string, unknown> = { name };
    if (budget) args.budget = budget;
    return callNative(this._db, "refreshAnswer", args) as SavedAnswer;
  }

  /** Deletes a saved answer; returns whether there was one. */
  deleteSavedAnswer(name: string): boolean {
    return (callNative(this._db, "deleteSavedAnswer", { name }) as { deleted: boolean }).deleted;
  }

  /**
   * Previews importing `bundle` now: a dry run with the full validation and write semantics
   * that commits nothing (only burned id counters advance). A schema failure is reported in
   * `failure`, not thrown. Apply it later with `Tx.importBundle`, which validates again.
   */
  previewBundle(bundle: Bundle, budget?: QueryBudget): BundlePreview {
    const args: Record<string, unknown> = { bundle };
    if (budget) args.budget = budget;
    return callNative(this._db, "previewBundle", args) as BundlePreview;
  }

  /**
   * Signs `bundle` with a 32-byte Ed25519 seed (`secretKey`, base64url) at `signedAt` (epoch ms).
   * The key never enters the database.
   */
  signBundle(bundle: Bundle, secretKey: string, signedAt: number): SignedBundle {
    return callNative(this._db, "signBundle", { bundle, secretKey, signedAt }) as SignedBundle;
  }

  /** Checks a signed bundle's signature and, with `trustedKeys`, its signer. Never throws for a bad signature. */
  verifyBundle(signed: SignedBundle, opts: SignedImportOptions = {}): BundleVerification {
    return callNative(this._db, "verifyBundle", { signed, ...opts }) as BundleVerification;
  }

  /** `previewBundle` of a signed bundle: verified first, and the result carries the signer's key id. */
  previewSignedBundle(
    signed: SignedBundle,
    opts: SignedImportOptions = {},
    budget?: QueryBudget,
  ): BundlePreview & { signer: string } {
    const args: Record<string, unknown> = { signed, ...opts };
    if (budget) args.budget = budget;
    return callNative(this._db, "previewBundle", args) as BundlePreview & { signer: string };
  }

  /** The live tags (or those of `view`), by name. */
  tags(view?: TimeRef): TagInfo[] {
    let v: ViewJson | undefined;
    if (view !== undefined) {
      if ("tx" in view) v = { kind: "asOf", tx: view.tx };
      else if ("tag" in view) v = { kind: "asOf", tag: view.tag };
      else v = { kind: "asOf", instant: timeArg(view.instant) };
    }
    return (callNative(this._db, "tags", v ? { view: v } : {}) as { tags: TagInfo[] }).tags;
  }

  /** Resolves a tag, a number or `"now"` to a committed transaction number. */
  resolve(ref: TxRefInput): number {
    return (callNative(this._db, "resolve", { ref }) as { t: number }).t;
  }

  /** The net change between two moments (`to` defaults to `"now"`). */
  diff(from: TxRefInput, to?: TxRefInput, opts?: DiffOptions): DiffReport {
    const args: Record<string, unknown> = { from, ...opts };
    if (to !== undefined) args.to = to;
    const r = callNative(this._db, "diff", args) as DiffReport;
    const dec = (xs: DiffEntry[]) =>
      xs.map((e) => ({ ...e, s: fromJson(e.s), p: fromJson(e.p), o: fromJson(e.o) }));
    return { ...r, added: dec(r.added), removed: dec(r.removed), transient: dec(r.transient) };
  }

  /** Previews a revert to `target` as a dry run; failures are reported, not thrown. */
  previewRevert(target: TxRefInput, opts?: { tagBefore?: string }): RevertPreview {
    return callNative(this._db, "previewRevert", { target, ...opts }) as RevertPreview;
  }

  /** The file's UUID and, in a fork, the record of its parent. */
  identity(): Identity {
    return callNative(this._db, "identity", {}) as Identity;
  }

  /** Forks this database into the new file `path`: a copy with its own identity. */
  fork(path: string, opts?: ForkOptions): ForkInfo {
    return callNative(this._db, "fork", { path, ...opts }) as ForkInfo;
  }

  /** The forks of this database with their state. */
  forks(): ForkEntry[] {
    return callNative(this._db, "forks", {}) as ForkEntry[];
  }

  /** How far the fork at `path` and this database have moved apart. */
  forkStatus(path: string): ForkStatus {
    return callNative(this._db, "forkStatus", { path }) as ForkStatus;
  }

  /** Records that a fork was thrown away; with `deleteFile`, deletes its file. */
  discardFork(uuid: string, opts?: DiscardForkOptions): void {
    callNative(this._db, "discardFork", { uuid, ...opts });
  }

  /** The sealing-key generations of a data subject, oldest first (empty when nothing was sealed for it). */
  sealKeyStatus(subject: TermInput): { generation: number; createdT: number; destroyedT: number | null; live: boolean }[] {
    return callNative(this._db, "sealKeyStatus", { subject: toJson(subject) }) as {
      generation: number;
      createdT: number;
      destroyedT: number | null;
      live: boolean;
    }[];
  }

  /** This file's origin number, 0 until it becomes a peer. */
  origin(): number {
    return callNative(this._db, "origin", {}) as number;
  }

  /** The origin registry: the numbers this file knows, with their UUIDs. */
  origins(): { n: number; uuid: string; label: string | null }[] {
    return callNative(this._db, "origins", {}) as { n: number; uuid: string; label: string | null }[];
  }

  /** The sync cursors per peer. */
  syncPeers(): { uuid: string; receivedToT: number; sentToT: number }[] {
    return callNative(this._db, "syncPeers", {}) as { uuid: string; receivedToT: number; sentToT: number }[];
  }

  /** Numbers a file without a lineage parent, once (1 to 4095). */
  setOrigin(origin: number): void {
    callNative(this._db, "setOrigin", { origin });
  }

  /** Makes the fork at `path` a peer: it takes the next origin number from this file. */
  makePeer(path: string): { uuid: string; origin: number; new: boolean } {
    return callNative(this._db, "makePeer", { path }) as { uuid: string; origin: number; new: boolean };
  }

  /** The changes of this file's transactions after `opts.since`, for a peer to merge. */
  exportChanges(opts?: ExportChangesOptions): ChangeSet {
    return callNative(this._db, "exportChanges", { ...opts }) as ChangeSet;
  }

  /** Dry-run preview of merging a change set; refusals are reported, not thrown. */
  previewMerge(changeSet: ChangeSet, opts?: MergeChangesOptions): MergePreview {
    return callNative(this._db, "previewMerge", { changeSet, ...opts }) as MergePreview;
  }

  /** Merges a peer's change set: the union of statements, the earliest retraction of each. */
  merge(changeSet: ChangeSet, opts?: MergeChangesOptions): MergeReport {
    return callNative(this._db, "merge", { changeSet, ...opts }) as MergeReport;
  }

  /** Dry-run preview of merging the fork at `path` back into this database. */
  previewMergeBack(path: string, opts?: MergeBackOptions): MergeBackReport {
    return callNative(this._db, "previewMergeBack", { path, ...opts }) as MergeBackReport;
  }

  /** Merges the net change of the fork at `path` back into this database. */
  mergeBack(path: string, opts?: MergeBackOptions): MergeBackReport {
    return callNative(this._db, "mergeBack", { path, ...opts }) as MergeBackReport;
  }

  /** Merges the fork at `path` back only if clean under `policy`; otherwise commits nothing. */
  mergeBackIfClean(path: string, policy?: MergePolicy, limit?: number): MergeBackReport {
    return callNative(this._db, "mergeBackIfClean", {
      path,
      ...(policy ? { policy } : {}),
      ...(limit !== undefined ? { limit } : {}),
    }) as MergeBackReport;
  }

  /** Records a pending merge-back request for the fork at `path` in lineage. */
  requestMergeBack(path: string, note?: string, opts?: MergeBackOptions): MergeRequest {
    return callNative(this._db, "requestMergeBack", {
      path,
      ...(note !== undefined ? { note } : {}),
      ...opts,
    }) as MergeRequest;
  }

  /** Lists pending merge-back requests recorded in this database. */
  mergeRequests(): MergeRequest[] {
    return callNative(this._db, "mergeRequests", {}) as MergeRequest[];
  }

  /** Records that a merge-back request for `fork` was declined with `reason`. */
  declineMergeBack(fork: string, reason: string): void {
    callNative(this._db, "declineMergeBack", { fork, reason });
  }

  /** Returns the fork provenance rows recorded for statement `eid`. */
  mergeSource(eid: number): MergeSourceEntry[] {
    return callNative(this._db, "mergeSource", { eid }) as MergeSourceEntry[];
  }

  /** Resolves a child-minted skolem IRI from `fork` to its parent id, or `null`. */
  resolveMerged(fork: string, iri: string): { id: number; iri: string } | null {
    return callNative(this._db, "resolveMerged", { fork, iri }) as { id: number; iri: string } | null;
  }

  /** Dry-run preview of undoing one merge-back transaction `mergeT` of `fork`. */
  previewUndoMergeBack(fork: string, mergeT: number, limit?: number): UndoMergeReport {
    return callNative(this._db, "previewUndoMergeBack", {
      fork,
      mergeT,
      ...(limit !== undefined ? { limit } : {}),
    }) as UndoMergeReport;
  }

  /** Undoes one merge-back transaction `mergeT` of `fork`. */
  undoMergeBack(fork: string, mergeT: number, limit?: number): UndoMergeReport {
    return callNative(this._db, "undoMergeBack", {
      fork,
      mergeT,
      ...(limit !== undefined ? { limit } : {}),
    }) as UndoMergeReport;
  }

  /** Dry-run preview of rebasing the fork at `oldPath` onto this parent's present state. */
  previewRebase(oldPath: string, opts?: RebaseOptions): RebaseReport {
    return callNative(this._db, "previewRebase", { oldPath, ...opts }) as RebaseReport;
  }

  /** Rebases the fork at `oldPath` onto this parent's present state at `dst`. */
  rebase(oldPath: string, dst: string, opts?: RebaseOptions): RebaseReport {
    return callNative(this._db, "rebase", { oldPath, dst, ...opts }) as RebaseReport;
  }

  /** Resolves a pre-rebase skolem IRI from `fork` to its id in this rebased fork, or `null`. */
  resolveRebased(fork: string, iri: string): { id: number; iri: string } | null {
    return callNative(this._db, "resolveRebased", { fork, iri }) as { id: number; iri: string } | null;
  }

  /** `View.reason` on the live database (`now()`). */
  reason(opts: ReasonOptions): ReasonResult {
    return this.now().reason(opts);
  }

  /** `View.ruleSetInfo` on the live database (`now()`). */
  ruleSetInfo(ruleSet: RuleSetInput): RuleSetInfo {
    return this.now().ruleSetInfo(ruleSet);
  }

  /** `View.datalog` on the live database (`now()`). */
  datalog(opts: DatalogOptions): DatalogResult {
    return this.now().datalog(opts);
  }

  /** `View.datalogReason` on the live database (`now()`). */
  datalogReason(opts: DatalogReasonOptions): DatalogReasonResult {
    return this.now().datalogReason(opts);
  }

  /** `View.programInfo` on the live database (`now()`). */
  programInfo(program: DatalogProgramOptions): ProgramInfo {
    return this.now().programInfo(program);
  }

  /** `View.explainDatalog` on the live database (`now()`). */
  explainDatalog(opts: DatalogOptions): DatalogExplain {
    return this.now().explainDatalog(opts);
  }

  /** `View.check` on the live database (`now()`). */
  check(opts: CheckOptions): CheckResult {
    return this.now().check(opts);
  }

  /**
   * Reasons with the stored rule set `ruleSet` on a snapshot and writes its conclusions as
   * derived beliefs in one transaction, supported by their premises and the rule-set
   * statement. Non-monotonic and clock-reading rule sets are refused
   * (`N3NotMaterializable`); a fired inference fuse aborts (`N3Contradiction`). With
   * `dryRun`, reports what would be written and writes nothing.
   */
  materialize(ruleSet: RuleSetInput, opts?: MaterializeOptions): MaterializeReport {
    const args = scopeArgs({ ruleSet: ruleSetJson(ruleSet) }, opts);
    if (opts?.requireComplete) args.requireComplete = true;
    if (opts?.dryRun) args.dryRun = true;
    if (opts?.budget) args.budget = opts.budget;
    const r = callNative(this._db, "materialize", args) as Record<string, unknown>;
    return {
      ...(r as unknown as MaterializeReport),
      ruleSet: fromJson(r.ruleSet),
      skolems: (r.skolems as unknown[]).map(fromJson),
      staleSupport: (r.staleSupport as Array<Record<string, unknown>>).map(decodeConclusion),
      unstorable: (r.unstorable as Array<Record<string, unknown>>).map(decodeConclusion),
    };
  }

  /**
   * Runs the stored Datalog program `program` on a snapshot and writes its conclusions as
   * derived beliefs in one transaction, supported by their premises and the program
   * statement. A re-run reports what already exists. With `dryRun`, reports what would be
   * written and writes nothing. An unknown program is refused (`UnknownProgram`).
   */
  materializeProgram(program: ProgramInput, opts?: MaterializeProgramOptions): MaterializeProgramReport {
    const args = scopeArgs({ stored: programJson(program) }, opts);
    if (opts?.requireComplete) args.requireComplete = true;
    if (opts?.dryRun) args.dryRun = true;
    if (opts?.budget) args.budget = opts.budget;
    const r = callNative(this._db, "materializeProgram", args) as Record<string, unknown>;
    const decode = (c: Record<string, unknown>): MaterializedConclusion => ({
      ...(c as unknown as MaterializedConclusion),
      s: datalogTerm(c.s),
      p: fromJson(c.p),
      o: datalogTerm(c.o),
    });
    return {
      ...(r as unknown as MaterializeProgramReport),
      program: fromJson(r.program),
      skolems: (r.skolems as unknown[]).map(fromJson),
      staleSupport: (r.staleSupport as Array<Record<string, unknown>>).map(decode),
      unstorable: (r.unstorable as Array<Record<string, unknown>>).map(decode),
    };
  }

  /** Refreshes the query planner's statistics (run after large imports). */
  optimize(): void { callNative(this._db, "optimize", {}); }

  /** Makes every committed transaction durable (a durable commit on redb, a WAL checkpoint on SQLite). */
  sync(): void { callNative(this._db, "sync", {}); }

  /** Reclaims free space in a redb file; returns false on SQLite. */
  compact(): boolean {
    return (callNative(this._db, "compact", {}) as { compacted: boolean }).compacted;
  }

  /** The storage backend of this database. */
  get backend(): "sqlite" | "redb" {
    return this.info().backend;
  }

  /**
   * Returns database metadata: file path, reader count, pathMaxHops, whether an import
   * session holds the write lease, and whether planner statistics are due.
   */
  info(): DatabaseInfo {
    return callNative(this._db, "info", {}) as DatabaseInfo;
  }
}
