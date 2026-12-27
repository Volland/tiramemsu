# Assistant: remember, correct, rewind, recall

<!-- type -->
```sh
uv run https://raw.githubusercontent.com/Volland/tiramemsu/v0.16.0/quickstarts/assistant/assistant.py
```

An assistant that can be corrected without forgetting. It remembers what a user said with a source and a confidence, corrects the fact when the user moves, answers "what did you think before?" from an as-of view, and finds memories by words. It writes `assistant.db` in the current directory and needs no network after install and no API key.

Features: `supersede`, layers on statements (source, confidence), as-of views, history, text recall with evidence.

Other ways to start it:

<!-- type -->
```sh
curl -O https://raw.githubusercontent.com/Volland/tiramemsu/v0.16.0/quickstarts/assistant/assistant.py
uv run assistant.py                         # or: pip install "tiramemsu==0.16.*" && python assistant.py
npx degit Volland/tiramemsu/quickstarts/assistant/node#v0.16.0 my-assistant
cd my-assistant && npm install && npm start  # the Node.js twin, same output
```

## Remember

A fact is a statement with an id. Its source and confidence are statements about that id: layers.

<!-- from: quickstarts/assistant/assistant.py#remember -->
```python
with db.transact() as tx:
    fact = tx.assert_(ada, lives_in, "Lisbon", valid_from="2026-03-01")
    tx.assert_(fact, source, "chat 2026-11-02")
    tx.assert_(fact, confidence, 0.9)
lisbon = tx.report.asserted[0]
print(f"1 remember: ada livesIn Lisbon -> statement {lisbon}, tx {tx.report.t}")
```

## Correct

A correction supersedes the statement: the old one is retracted, a new one takes its place, and the layers come along. Nothing is deleted.

<!-- from: quickstarts/assistant/assistant.py#correct -->
```python
with db.transact() as tx:
    tx.supersede(lisbon, o="Porto", valid_from="2026-12-01")
porto = tx.report.superseded[0]["new"]
print(f"2 correct: Lisbon -> Porto, statement {lisbon} superseded by {porto}, tx {tx.report.t}")
```

## Rewind

The current view answers Porto. The view as of transaction 1 answers Lisbon, exactly as the assistant believed then. History holds both.

<!-- from: quickstarts/assistant/assistant.py#rewind -->
```python
print(f"3 now: ada lives in {where_does_ada_live(db.now())}")
print(f"4 as of tx 1: ada lives in {where_does_ada_live(db.as_of(tx=1))}")
history = db.history().triples(s=ada, p=lives_in)
for row in history:
    state = "live" if row.t_ret is None else f"retracted at tx {row.t_ret} ({row.ret_kind})"
    print(f"5 history: statement {row.eid} {name(row.o)} added at tx {row.t_add}, {state}")
```

## Recall

Text recall ranks statements by words, then by evidence: confidence, confirmations, authors, recency.

<!-- from: quickstarts/assistant/assistant.py#recall -->
```python
for hit in db.now().text_search("Porto"):
    src = db.now().triples(s=Stmt(hit.eid), p=source)[0].o
    print(f"6 recall 'Porto': statement {hit.eid} {name(hit.s)} {name(hit.p)} {hit.text}"
          f" (source: {src}, confidence {hit.evidence.confidence})")
for hit in db.as_of(tx=1).text_search("Lisbon"):
    conf = hit.evidence.confidence
    print(f"7 recall 'Lisbon' as of tx 1: statement {hit.eid} {hit.text}, confidence {conf}")
```

## What it prints

<!-- from: quickstarts/assistant/expected.txt -->
```text
1 remember: ada livesIn Lisbon -> statement 1, tx 1
2 correct: Lisbon -> Porto, statement 1 superseded by 4, tx 2
3 now: ada lives in Porto
4 as of tx 1: ada lives in Lisbon
5 history: statement 1 Lisbon added at tx 1, retracted at tx 2 (supersede)
5 history: statement 4 Porto added at tx 2, live
6 recall 'Porto': statement 4 ada livesIn Porto (source: chat 2026-11-02, confidence 0.9)
7 recall 'Lisbon' as of tx 1: statement 1 Lisbon, confidence 0.9
```

The Node.js program in `node/assistant.mjs` prints the same lines. CI runs both against the packages built from the repository and compares them with `expected.txt`.
