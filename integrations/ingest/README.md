# tiramemsu-ingest

Turn conversations and documents into [tiramemsu](https://github.com/Volland/tiramemsu) memory writes with **your own model**. The model proposes facts. Fixed rules, not the model, decide what each fact does to memory. A fact that contradicts memory waits for you to decide. Nothing is written until you call `plan.apply()`.

```
pip install tiramemsu-ingest
```

The package depends only on `tiramemsu`. It has no model provider SDK as a dependency and makes no network call of its own: you pass the model as a function.

## How it works

1. **Extract.** Each chunk of a conversation or document goes to your model, with the predicates it may use and the facts memory already holds about the entities named in the chunk. The model returns candidate facts: subject, predicate, object, confidence, the exact quote that states the fact and, when the text gives one, a time expression.
2. **Validate.** A candidate is rejected, with the reason, when its predicate is not in your vocabulary, its quote is not in the source, its confidence is outside [0, 1], it names a reserved `sys:` term, or a premise it cites is not live. A relative time such as "since last March" is resolved against the time of the message it came from.
3. **Resolve.** Subject and object names are matched to existing nodes by label. Matching uses a text search and, if you pass an embedding function, a vector search. One clear match is used; several close ones become an *ambiguous* item; no match plans a new node.
4. **Plan by rule.**

   | Memory holds | The plan |
   |---|---|
   | nothing for this subject and predicate | `assert` |
   | the same value, with overlapping valid time | `confirm` the existing statement, or `already_recorded` if this source recorded it |
   | a value this source recorded before, since superseded or retracted | `already_recorded` |
   | a different value, on a predicate not declared `many` | a **conflict** item, written only after you resolve it |
   | nothing, and the model cited premises | `derive`, with the premises as support |

   The plan never asserts over a different live value of a cardinality-one predicate: the store would silently retract the old value.
5. **Preview.** The plan's ops are run with `dry_run`, so `plan.preview` shows everything the transaction would do, including any cascade or cardinality retractions.
6. **Apply.** Applying writes in one transaction. If memory changed since planning so that an op no longer holds, it fails with `StalePlan`, and `plan.replan()` plans the same sources again against memory as it is now, answering from this run's recorded model responses. You can also apply into a fork for review.

Every asserted, derived or superseded statement gets confidence, source and quote layers. The transaction carries `sys:author`, `sys:source` and `sys:reason "ingest <run id>"`.

## Quick start

The model here is a stand-in that returns fixed answers. Swap in one of the wrappers below.

```python
from datetime import datetime, timezone
from tiramemsu import Database, Iri
from tiramemsu_ingest import Conversation, Message, Predicate, Vocabulary, ingest

V = "urn:example:v:"
vocabulary = Vocabulary([
    Predicate(V + "livesIn", "lives in"),
    Predicate(V + "worksAt", "works at"),
    Predicate(V + "speaks", "speaks", kind="literal"),
])

def model(request):
    # A real model reads request["messages"] and answers in request["json_schema"].
    text = request["messages"][-1]["content"]
    facts = []
    if "Porto" in text:
        facts.append({"subject": "Ana", "predicate": V + "livesIn", "object": "Porto",
                      "confidence": 0.8, "quote": "I live in Porto"})
    if "Lisbon" in text:
        facts.append({"subject": "Ana", "predicate": V + "livesIn", "object": "Lisbon",
                      "confidence": 0.9, "quote": "I moved to Lisbon",
                      "time_expression": "last month"})
    if "Globex" in text:
        facts.append({"subject": "Ana", "predicate": V + "worksAt", "object": "Globex",
                      "confidence": 0.9, "quote": "I work at Globex"})
    return {"json": {"facts": facts}}

db = Database("memory.tiramemsu")
with db.transact() as tx:  # livesIn holds one value at a time
    tx.assert_(Iri(V + "livesIn"), Iri("urn:tiramemsu:sys:cardinality"), Iri("urn:tiramemsu:sys:one"))

june = datetime(2026, 6, 10, tzinfo=timezone.utc)
s1 = Conversation("s1", [Message("m1", "Hi, I'm Ana. I live in Porto and I work at Globex.", speaker="Ana", timestamp=june)])

plan = ingest(db, s1, llm=model, vocabulary=vocabulary, author="onboarding-bot")
print([item.kind for item in plan.items])
# → ['assert', 'assert']
print(db.resolve("now") == plan.base_t)   # nothing written yet
# → True
report = plan.apply()
```

The same conversation again plans nothing: every fact is already recorded from this source.

```python
again = ingest(db, s1, llm=model, vocabulary=vocabulary)
print([item.kind for item in again.items], again.ops)
# → ['already_recorded', 'already_recorded'] []
```

## Conflicts wait for you

A later session says Ana moved. Because `livesIn` holds one value at a time, this is a conflict item. No op touches `livesIn` until you resolve it.

```python
july = datetime(2026, 7, 2, tzinfo=timezone.utc)
s2 = Conversation("s2", [Message("m1", "I moved to Lisbon last month.", speaker="Ana", timestamp=july)])
plan = ingest(db, s2, llm=model, vocabulary=vocabulary)
[conflict] = plan.unresolved
print(conflict.kind, [c["o"] for c in conflict.conflicting], conflict.candidate.quote)
# → conflict ['Porto'] I moved to Lisbon
print(conflict.candidate.time_expression, conflict.candidate.valid_from.date())
# → last month 2026-06-01

plan.resolve(conflict, "supersede", valid_from=datetime(2026, 6, 1, tzinfo=timezone.utc))
plan.apply()
```

The superseded value stays in history:

```python
ana = db.now().triples(p=Iri("http://www.w3.org/2000/01/rdf-schema#label"), o="Ana")[0].s
name = lambda node: db.now().triples(s=node, p=Iri("http://www.w3.org/2000/01/rdf-schema#label"))[0].o
print(sorted((name(st.o), st.ret_kind) for st in db.history().triples(s=ana, p=Iri(V + "livesIn"))))
# → [('Lisbon', None), ('Porto', 'supersede')]
```

A conflict takes `"supersede"` (with the valid time you confirm), `"keep_both"` or `"skip"`. `"keep_both"` is refused on a cardinality-one predicate, because the store keeps only one live value. An ambiguous item takes one of its matched nodes, `"new"` or `"skip"`. `plan.resolve_all(fn)` hands every unresolved item to your function. `plan.apply(partial=True)` writes everything except unresolved items; without it, unresolved items raise `UnresolvedItems`.

## Review in a fork

`plan.apply(into_fork="ingest-s7", fork_dir=...)` creates `fork_dir` if it is missing, forks the store, or reuses the active fork with that label, and commits the plan in the fork. It returns the parent's merge-back preview. The parent gets only the fork record; merging back is your call, through `db.merge_back(path)` or `db.request_merge_back(path)` under the parent's merge policy.

```python
import tempfile
s3 = Conversation("s3", [Message("m1", "These days I work at Globex, still.", speaker="Ana", timestamp=july)])
plan = ingest(db, s3, llm=model, vocabulary=vocabulary)
preview = plan.apply(into_fork="ingest-s3", fork_dir=tempfile.mkdtemp())
print(preview["clean"], plan.fork_path.endswith("ingest-s3.tiramemsu"))
# → True True
```

## Model wrappers

A model is any function from a `ModelRequest` (`messages`, `json_schema`, `temperature`) to a `ModelResponse` (`json` or `text`, and optional `usage`). These wrappers are a few lines each, to copy and adapt; they are not dependencies. Each one is type-checked in this package's tests against the request and response types.

**Anthropic** (`pip install anthropic`; credentials: `ant auth login`, or set `ANTHROPIC_API_KEY`; the ant CLI: https://platform.claude.com/docs/en/cli-sdks-libraries/cli/quickstart). Claude Opus 5.6 rejects `temperature`, so the wrapper leaves it out. The model requires 30-day data retention; under zero data retention use `claude-opus-5-5`. The wrapper enables server-side refusal fallbacks.

```python
# wrapper: anthropic
import anthropic
from tiramemsu_ingest import ModelRequest, ModelResponse

client = anthropic.Anthropic()

def claude(request: ModelRequest) -> ModelResponse:
    system = "\n".join(m["content"] for m in request["messages"] if m["role"] == "system")
    response = client.beta.messages.create(
        model="claude-opus-5-6",
        max_tokens=16000,
        system=system,
        messages=[{"role": m["role"], "content": m["content"]} for m in request["messages"] if m["role"] != "system"],
        output_config={"format": {"type": "json_schema", "schema": request["json_schema"]}},
        betas=["server-side-fallback-2026-07-01"],
        fallbacks="default",
    )
    if response.stop_reason != "end_turn":  # refusal, max_tokens or schema_enforcement_failed
        raise RuntimeError(f"no answer: {response.stop_reason}")
    text = next(block.text for block in response.content if block.type == "text")
    usage = {"input_tokens": response.usage.input_tokens, "output_tokens": response.usage.output_tokens}
    return {"text": text, "usage": usage}
```

**OpenAI** (`pip install openai`):

```python
# wrapper: openai
from typing import cast

from openai import OpenAI
from openai.types.chat import ChatCompletionMessageParam
from tiramemsu_ingest import ModelRequest, ModelResponse

openai_client = OpenAI()

def gpt(request: ModelRequest) -> ModelResponse:
    response = openai_client.chat.completions.create(
        model="gpt-5",
        messages=cast(list[ChatCompletionMessageParam], request["messages"]),
        response_format={"type": "json_schema", "json_schema": {"name": "facts", "schema": request["json_schema"]}},
    )
    u = response.usage
    usage = {"input_tokens": u.prompt_tokens, "output_tokens": u.completion_tokens} if u else {}
    return {"text": response.choices[0].message.content or "", "usage": usage}
```

**Ollama** (`pip install ollama`, a local model):

```python
# wrapper: ollama
import ollama
from tiramemsu_ingest import ModelRequest, ModelResponse

def local(request: ModelRequest) -> ModelResponse:
    response = ollama.chat(
        model="llama3.1",
        messages=list(request["messages"]),
        format=request["json_schema"],
        options={"temperature": request["temperature"]},
    )
    return {"text": response["message"]["content"]}
```

**LiteLLM** (`pip install litellm`, any provider it routes to):

```python
# wrapper: litellm
import litellm
from tiramemsu_ingest import ModelRequest, ModelResponse

def routed(request: ModelRequest) -> ModelResponse:
    response = litellm.completion(
        model="ollama/llama3.1",
        messages=list(request["messages"]),
        response_format={"type": "json_schema", "json_schema": {"name": "facts", "schema": request["json_schema"]}},
    )
    return {"text": response.choices[0].message.content or ""}
```

Pass `embed=` a function from a list of strings to a list of vectors to add vector matching. The labels of new nodes are then stored with their embeddings, under `embedding_model`. Without it, matching is by text only and no vector is written.

## Run records and replay (evaluation)

Every plan keeps a run record, `plan.run_record`. It is JSON, so it can be saved and compared across runs:

| Key | Content |
|---|---|
| `format` | `tiramemsu-ingest-run/1` |
| `run_id`, `version`, `author` | the run, the package version, the configured author |
| `store` | `{"uuid", "base_t"}`: the store and the transaction the plan was made against |
| `sources` | the conversations and documents, with message ids and times |
| `vocabulary` | the predicates, with the cardinality read from the store |
| `model_calls` | `[{"hash", "chunk", "request", "response", "seconds"}]`, one per chunk |
| `items` | every item with its candidate, resolution and reason (`IngestPlan.to_json()` has the same items and ops) |
| `ops` | the bridge ops the plan compiles to |
| `preview` | the dry-run report |
| `apply` | the apply report, or `null`; `fork` names the fork when applied into one |
| `timings` | seconds spent in `extract`, `resolve`, `plan` and `apply` |
| `usage` | token counts summed from the responses' `usage` |

`RecordedModel(record)` answers the same requests from a record by request hash, and raises `MissingResponse` on a request the record lacks (or calls `fallback=`). Rerunning on a copy of the store with the same `run_id` gives the same plan without calling the model. `RecordedModel(record, match="chunk")` matches a request by its chunk instead, ignoring the known facts in the system prompt, which change when memory does; `plan.replan()` uses it. Observers (`observers=[fn]`) receive `extract`, `resolve`, `plan` and `apply` events with the run id.

A benchmark loop ingests sessions in order and asks questions as of a time:

```python
from tiramemsu_ingest import RecordedModel

bench = Database("bench.tiramemsu")
with bench.transact() as tx:
    tx.assert_(Iri(V + "livesIn"), Iri("urn:tiramemsu:sys:cardinality"), Iri("urn:tiramemsu:sys:one"))
after = {}
for session in (s1, s2):
    p = ingest(bench, session, llm=model, vocabulary=vocabulary)
    p.resolve_all(lambda item: ("supersede", {}) if item.kind == "conflict" else "new")
    after[session.id] = p.apply().t
ana_b = bench.now().triples(p=Iri("http://www.w3.org/2000/01/rdf-schema#label"), o="Ana")[0].s
where = lambda view: [name_b(st.o) for st in view.triples(s=ana_b, p=Iri(V + "livesIn"))]
name_b = lambda node: bench.now().triples(s=node, p=Iri("http://www.w3.org/2000/01/rdf-schema#label"))[0].o
print(where(bench.as_of(tx=after["s1"])), where(bench.now()))
# → ['Porto'] ['Lisbon']
fresh = lambda: Database(tempfile.mktemp(suffix=".tiramemsu"))  # two stores in the same state
first = ingest(fresh(), s1, llm=model, vocabulary=vocabulary)
replayed = ingest(fresh(), s1, llm=RecordedModel(first.run_record), vocabulary=vocabulary, run_id=first.run_id)
print(replayed.to_json() == first.to_json())
# → True
```

## The vocabulary it writes

All under `urn:tiramemsu:ingest:`. Every name can be changed with `layers=Layers(...)`.

| Predicate | On | Value |
|---|---|---|
| `confidence` | a written statement | the candidate's confidence |
| `source` | a written statement | the source node: `source:<source id>/<message id or offsets>` |
| `quote` | a written statement | the evidence quote |
| `document`, `messageId`, `offsets`, `uri` | a source node | the conversation id or document URI, and where in it |

`confidence`, `source` and `quote` are declared statement-typed (`sys:subjectType sys:STMT`) on first use. To review conflicts with these layers, call `view.conflicts(confidence=Iri(Layers().confidence), source=Iri(Layers().source))`.

## What it does not do

- It never deletes, and never lets the model choose an update. Corrections are supersedes that you resolve, and the old value stays in history.
- It does not erase. Text a fact quotes stays in history; for data that must go, see `sys:sensitive` and `erase_subject` in the tiramemsu binding.
- No Node package yet. The plan's JSON (`tiramemsu-ingest-plan/1`) and the run record are the contract a port or a review UI can read.
- No per-model prompt tuning, no image or audio input, no summarisation. The default prompt and schema are `SYSTEM_PROMPT` and `FACT_SCHEMA`; pass `prompt=` to replace the prompt.

## Development

```
python -m venv .venv && . .venv/bin/activate
pip install maturin && (cd ../../bindings/python && maturin develop)
pip install -e ".[test]"
pytest            # runs with sockets disabled
mypy
```

## License

MIT OR Apache-2.0
