// @tiramemsu/ai-sdk: tiramemsu memory for the Vercel AI SDK.
import { TiramemsuMemory, type MemoryOptions, type Scope } from "./memory.js";
import { memoryMiddleware, type MiddlewareOptions } from "./middleware.js";
import { memoryTools } from "./tools.js";

/** A memory with its AI SDK surfaces: tools, direct calls and an opt-in middleware. */
export class Memory extends TiramemsuMemory {
  /** `recall_memory`, `remember`, `correct_memory` and `forget_memory` for one scope. */
  tools(scope: Scope): ReturnType<typeof memoryTools> {
    return memoryTools(this, scope);
  }

  /** A read-only middleware that adds recalled memories to new user turns. Off unless used. */
  middleware(scope: Scope, options?: MiddlewareOptions) {
    return memoryMiddleware(this, scope, options);
  }
}

/** Opens (or adopts) a memory file and returns its tools, direct calls and middleware. */
export function createTiramemsuMemory(options: MemoryOptions): Memory {
  return new Memory(options);
}

export {
  TiramemsuMemory,
  type CloseThreadResult,
  type CorrectInput,
  type CorrectResult,
  type DirectRecallInput,
  type Evidence,
  type ForgetInput,
  type ForgetResult,
  type FunctionEmbedding,
  type MemoryHit,
  type MemoryObject,
  type MemoryOptions,
  type ModelEmbedding,
  type ObjectInput,
  type RecallInput,
  type RecallResult,
  type RememberInput,
  type RememberResult,
  type Scope,
  type ThreadBranches,
} from "./memory.js";
export { memoryTools, DESCRIPTIONS } from "./tools.js";
export { memoryMiddleware, formatHits, type MemoryMiddleware, type MiddlewareOptions } from "./middleware.js";
export { MemoryError, encodeName, decodeName, threadLabel, DEFAULT_BASE } from "./names.js";
