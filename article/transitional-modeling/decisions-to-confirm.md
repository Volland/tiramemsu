# Decisions to confirm

1. **Statement Graph versus quint.** The code runs on today's statement model (sqlite host). Nothing in the crate depends on that, since it uses only `assert` and SPARQL reads, but I did not try it on redb or think through either new model.
2. **Assertion time is transaction time.** It makes `T` automatic and tamper-resistant, but importing assertions with their original dates needs a different path, because the instant cannot be backdated. Alternative: store `T` as an explicit statement and keep transaction time as audit time.
3. **Alpha across positors.** Not combined. Information in effect returns every positor's opinion. Which calculus (and where trust weights live: a statement on the positor, or on each assertion) is open.
4. **Reading of the boundary rule.** I group by (dset, appearance time) over each positor's latest non-zero opinions. The paper's version may be broader.
5. **Reassertion and restatement test expectations** are derived from the algorithm. The brief gave none.
6. **The paper PDF was not attached.** I worked from the brief's description, so check my paraphrase of the paper against it before publishing.
7. **Hash.** FNV-1a 128-bit stand-in, not cryptographic.
8. **Not built:** SQL window-function view and index, layer 2 (trust, lineage), model layer, benchmarks.
9. **Concurrency.** Sequence numbers come from a read before the write, which is safe for one writer in one process and not across processes.
