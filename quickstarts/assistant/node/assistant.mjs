// @tg: implements:: [[openspec:quickstart-templates#One-line start]]
// @tg: implements:: [[openspec:quickstart-templates#Four use-case templates]]
//
// A correctable assistant: remember, correct, rewind, recall. The same program as
// ../assistant.py, printing the same transcript. Start it with `npm start`; it
// writes assistant.db in the current directory.

import { readdirSync, unlinkSync } from "node:fs";
import { Database, iri, stmt } from "@tiramemsu/node";

const V = "urn:tiramemsu:v:";
const ada = iri(V + "ada"), livesIn = iri(V + "livesIn");
const source = iri(V + "source"), confidence = iri(V + "confidence");

/** The local name of an IRI, or the value of a literal. */
const name = (t) => (t && typeof t === "object" && "iri" in t ? t.iri.replace(V, "") : t && typeof t === "object" && "lex" in t ? t.lex : String(t));

const whereDoesAdaLive = (view) =>
  view.triples({ s: ada, p: livesIn }).map((r) => name(r.o)).sort().join(", ") || "(nothing)";

// Start from a fresh file so every run prints the same transcript.
for (const f of readdirSync(".")) if (f.startsWith("assistant.db")) unlinkSync(f);
const db = Database.open("assistant.db", { textIndex: true });

// region: remember
let report = db.transact((tx) => {
  const fact = tx.assert(ada, livesIn, "Lisbon", { validFrom: "2026-03-01" });
  tx.assert(fact, source, "chat 2026-11-02");
  tx.assert(fact, confidence, 0.9);
});
const lisbon = report.asserted[0];
console.log(`1 remember: ada livesIn Lisbon -> statement ${lisbon}, tx ${report.t}`);
// endregion

// region: correct
report = db.transact((tx) => {
  tx.supersede(lisbon, { o: "Porto", validFrom: "2026-12-01" });
});
const porto = report.superseded[0].new;
console.log(`2 correct: Lisbon -> Porto, statement ${lisbon} superseded by ${porto}, tx ${report.t}`);
// endregion

// region: rewind
console.log(`3 now: ada lives in ${whereDoesAdaLive(db.now())}`);
console.log(`4 as of tx 1: ada lives in ${whereDoesAdaLive(db.asOf({ tx: 1 }))}`);
for (const row of db.history().triples({ s: ada, p: livesIn })) {
  const state = row.tRet === null ? "live" : `retracted at tx ${row.tRet} (${row.retKind})`;
  console.log(`5 history: statement ${row.eid} ${name(row.o)} added at tx ${row.tAdd}, ${state}`);
}
// endregion

// region: recall
for (const hit of db.now().textSearch("Porto")) {
  const src = name(db.now().triples({ s: stmt(hit.eid), p: source })[0].o);
  console.log(`6 recall 'Porto': statement ${hit.eid} ${name(hit.s)} ${name(hit.p)} ${hit.text}` +
    ` (source: ${src}, confidence ${hit.evidence.confidence})`);
}
for (const hit of db.asOf({ tx: 1 }).textSearch("Lisbon")) {
  console.log(`7 recall 'Lisbon' as of tx 1: statement ${hit.eid} ${hit.text}, confidence ${hit.evidence.confidence}`);
}
// endregion
