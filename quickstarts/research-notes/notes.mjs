// @tg: implements:: [[openspec:quickstart-templates#One-line start]]
// @tg: implements:: [[openspec:quickstart-templates#Four use-case templates]]
//
// Research notes with provenance: each note carries its source, page and confidence,
// recall mixes words and vectors, an answer cites the statements it rests on, a saved
// answer goes stale when a cited note is retracted, and the answer with its notes is
// shared as a signed bundle. Start it with `npm start`; it writes notes.db here.

import { readdirSync, unlinkSync } from "node:fs";
import { Database, iri } from "@tiramemsu/node";

const V = "urn:tiramemsu:v:";
const v = (local) => iri(V + local);
const name = (t) => (t && typeof t === "object" && "iri" in t ? t.iri.replace(V, "") : t && typeof t === "object" && "lex" in t ? t.lex : String(t));

// region: embed
// @tg: implements:: [[openspec:quickstart-templates#Templates run offline without keys]]
// Offline embeddings by feature hashing: each lowercased word adds 1 to one of 64
// dimensions (FNV-1a), and the vector is normalized. No network, no key, no
// download, the same ranking every run. Replace this one function with a real
// model; a different model is a new embedding index (MODEL below).
const MODEL = "urn:example:models:hash64";
const DIMENSIONS = 64;
function embed(text) {
  const vector = new Array(DIMENSIONS).fill(0);
  for (const word of text.toLowerCase().match(/[a-z0-9:]+/g) ?? []) {
    let h = 0x811c9dc5;
    for (const ch of word) h = Math.imul(h ^ ch.charCodeAt(0), 0x01000193) >>> 0;
    vector[h % DIMENSIONS] += 1;
  }
  const norm = Math.hypot(...vector) || 1;
  return vector.map((x) => x / norm);
}
// endregion

for (const f of readdirSync(".")) if (f.startsWith("notes.db")) unlinkSync(f);
const db = Database.open("notes.db", { textIndex: true });

// region: notes
const NOTES = [
  ["snodgrass-1999", 12, 0.9, "Valid time is when a fact holds in the world; transaction time is when the database recorded it."],
  ["sql-2011", 3, 0.95, "SQL:2011 added system-versioned tables, which keep transaction time for every row."],
  ["blog-2019", 1, 0.4, "SQL:2011 added system-versioned tables in 2016, after a long debate."],
  ["kulkarni-2012", 7, 0.85, "Application-time period tables in SQL:2011 record valid time chosen by the application."],
];
const report = db.transact((tx) => {
  tx.defineEmbeddingModel(MODEL, DIMENSIONS);
  NOTES.forEach(([source, page, confidence, text], i) => {
    const note = tx.assert(v(`note${i + 1}`), v("text"), text);
    tx.assert(note, v("source"), source);
    tx.assert(note, v("page"), page);
    tx.assert(note, v("confidence"), confidence);
    tx.setEmbedding(note, MODEL, embed(text));
  });
});
const notes = db.now().triples({ p: v("text") }).map((t) => t.eid);
console.log(`1 four notes with source, page and confidence layers: statements ${notes.join(", ")}, tx ${report.t}`);
// endregion

const layer = (eid, p) => name(db.now().triples({ s: { stmt: eid }, p: v(p) })[0].o);

// region: recall
const question = "When did SQL add system-versioned tables?";
const hits = db.now().recall({ text: "system-versioned tables", model: MODEL, vector: embed(question), limit: 3 });
for (const h of hits) {
  console.log(`2 recall #${h.rank}: statement ${h.eid} (${layer(h.eid, "source")}, p. ${layer(h.eid, "page")},` +
    ` confidence ${h.evidence.confidence}) text rank ${h.textRank}, vector rank ${h.vectorRank}`);
}
// endregion

// region: answer
// The answer is a belief derived from the notes it cites: if one of them is retracted,
// the answer is retracted with it.
const cited = hits.filter((h) => h.evidence.confidence >= 0.8 && h.textRank !== null).map((h) => h.eid);
db.transact((tx) => {
  tx.meta(iri("urn:tiramemsu:sys:reason"), question);
  tx.derive(v("answer1"), v("says"), "SQL:2011 added system-versioned tables.", cited);
});
const answer = db.now().triples({ s: v("answer1") })[0].eid;
console.log(`3 answer: statement ${answer} "SQL:2011 added system-versioned tables." cites statements ${cited.join(", ")}`);
// endregion

// region: saved
const saved = db.saveAnswer("sql-2011", {
  text: `PREFIX v: <${V}> SELECT ?note ?text WHERE { ?note v:text ?text FILTER(CONTAINS(?text, "system-versioned")) } ORDER BY ?note`,
});
console.log(`4 saved answer "${saved.name}": ${saved.result.rows.length} rows, rests on statements ${saved.dependencies.join(", ")}, ${saved.status}`);
// endregion

// region: share
const SECRET = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE"; // a demo key: generate your own
const bundle = db.now().bundle(answer);
const signed = db.signBundle(bundle, SECRET, Date.UTC(2026, 11, 1));
const check = db.verifyBundle(signed);
console.log(`5 signed bundle of the answer: ${bundle.statements.length} statements, valid ${check.valid}`);
const forged = structuredClone(signed);
forged.bundle.statements.find((st) => st.p === V + "says").o.lex = "SQL:1999 added system-versioned tables.";
console.log(`6 the same bundle with its answer edited: valid ${db.verifyBundle(forged).valid}`);
// endregion

// region: stale
const wrong = notes[2]; // the blog post gives the wrong year
db.transact((tx) => {
  tx.meta(iri("urn:tiramemsu:sys:reason"), "blog post contradicts the standard");
  tx.retract(wrong);
});
for (const inv of db.checkSavedAnswers()) {
  console.log(`7 check: "${inv.name}" is ${inv.status} (${inv.cause}), event retracts statement ${inv.event.eid}`);
}
const refreshed = db.refreshAnswer("sql-2011");
console.log(`8 refreshed: ${refreshed.result.rows.length} row, rests on statements ${refreshed.dependencies.join(", ")}, ${refreshed.status}`);
const live = db.now().triples({ s: v("answer1") }).length;
console.log(`9 answer statement ${answer} live: ${live === 1}`);
// endregion
