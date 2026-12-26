// Names the model uses, and the IRIs the store keeps (design A2).
import { createHash } from "node:crypto";
import { iri, type IriTerm } from "@tiramemsu/node";

export const DEFAULT_BASE = "urn:tiramemsu:ai:";
export const V = "urn:tiramemsu:v:";
export const SYS = "urn:tiramemsu:sys:";
export const FORK_IRI_PREFIX = "urn:tiramemsu:fork:";

export const V_TEXT = iri(`${V}text`);
export const V_NOTE = iri(`${V}note`);
export const V_CONFIDENCE = iri(`${V}confidence`);
export const V_SOURCE = iri(`${V}source`);
export const SYS_AUTHOR = iri(`${SYS}author`);
export const SYS_SOURCE = iri(`${SYS}source`);
export const SYS_REASON = iri(`${SYS}reason`);
export const SYS_CONFIRMED_BY = iri(`${SYS}confirmedBy`);

const UNRESERVED = /^[A-Za-z0-9._~-]$/;

/**
 * The one percent-encoding rule of names: every UTF-8 byte of a character
 * outside `A-Z a-z 0-9 . _ ~ -` becomes `%XX` (upper-case hex). Encoding is
 * injective, so two different names never share an IRI.
 */
export function encodeName(name: string): string {
  let out = "";
  for (const ch of name) {
    if (UNRESERVED.test(ch)) {
      out += ch;
    } else {
      for (const b of Buffer.from(ch, "utf8")) out += `%${b.toString(16).toUpperCase().padStart(2, "0")}`;
    }
  }
  return out;
}

/** The inverse of {@link encodeName}. */
export function decodeName(encoded: string): string {
  return decodeURIComponent(encoded);
}

/** A name with its surrounding white space removed; empty names are refused. */
export function checkName(value: unknown, field: string): string {
  if (typeof value !== "string") throw new MemoryError("InvalidArgument", `${field} must be a string`);
  const name = value.trim();
  if (name.length === 0) throw new MemoryError("InvalidArgument", `${field} must not be empty`);
  if (name.length > 512) throw new MemoryError("InvalidArgument", `${field} is longer than 512 characters`);
  return name;
}

/** An absolute IRI as given (`scheme:...`), or a name under `base` at `prefix`. */
export function iriOf(base: string, prefix: string, value: string): IriTerm {
  return /^[A-Za-z][A-Za-z0-9+.-]*:/.test(value) ? iri(value) : iri(`${base}${prefix}${encodeName(value)}`);
}

/** A fork label (1-64 of `[A-Za-z0-9._-]`, no leading dot) derived from a thread id. */
export function threadLabel(threadId: string): string {
  const plain = `thread-${threadId}`;
  if (/^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$/.test(plain)) return plain;
  const hash = createHash("sha256").update(threadId, "utf8").digest("hex").slice(0, 8);
  const clean = plain.replace(/[^A-Za-z0-9._-]/g, "-").slice(0, 55);
  return `${clean}-${hash}`;
}

/** An error of a memory operation, with a machine-readable code. */
export class MemoryError extends Error {
  constructor(
    public readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "MemoryError";
  }
}
