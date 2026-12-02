// Scenario: two people edit one record offline for days, an agent rewrites the file on disk,
// then both reconnect. Checks convergence, duplication, conflicts, history and partial restore.
import { LoroDoc } from 'loro-crdt';
import { Client, applyMarkdown, projectMd, reconnect, commit, advance, newPeer, sha, parseMd } from './lib.js';

const ok = (cond, msg) => console.log(`${cond ? 'PASS' : 'FAIL'}  ${msg}`);
const section = (t) => console.log(`\n=== ${t} ===`);

const initial = `---
id: 01JTOPIC0001
type: topic
status: to stream
owner: "[[Theo]]"
tags: [ai, tooling]
---
# Why I still use Notion

Intro paragraph about the pipeline.

## Research

Notion died during filming today.

## Thumbnail ideas

- angry face
- notion logo on fire
`;

const server = newPeer(100);
const ana = new Client('Ana (laptop)', 1, server);
const nico = new Client('Nico (desktop)', 2, server);

section('1. Create once, everyone else pulls');
applyMarkdown(ana.doc, initial);
commit(ana.doc, 'Ana: create note');
ana.push();
nico.pull();
ok(projectMd(nico.doc) === projectMd(ana.doc), 'Nico sees the same file as Ana');
const reparsed = projectMd(ana.doc);
const before = ana.doc.oplogVersion().toJSON();
applyMarkdown(ana.doc, reparsed);
ok(ana.doc.getPendingTxnLength() === 0, 'Re-importing our own projected file creates no edits (echo is a no-op)');
ok(JSON.stringify([...before]) === JSON.stringify([...ana.doc.oplogVersion().toJSON()]), 'Version unchanged after echo');

section('2. Both go offline for three days');
advance(24);
// Ana: edits intro, moves card to "in progress", adds a tag, rewrites the Notion sentence
let t = ana.doc.getText('body');
applyMarkdown(ana.doc, projectMd(ana.doc)
  .replace('Intro paragraph about the pipeline.', 'Intro: how one Notion workspace runs the whole channel.')
  .replace('Notion died during filming today.', 'Notion went down mid-recording, twice.')
  .replace('status: to stream', 'status: in progress')
  .replace('tags:\n  - ai\n  - tooling', 'tags:\n  - ai\n  - tooling\n  - notion'));
commit(ana.doc, 'Ana: edit intro, status, research');

advance(30);
// Nico: sets status to recorded, adds a different tag, rewrites the same Notion sentence
applyMarkdown(nico.doc, projectMd(nico.doc)
  .replace('status: to stream', 'status: recorded')
  .replace('Notion died during filming today.', 'Notion crashed while I was filming.')
  .replace('tags:\n  - ai\n  - tooling', 'tags:\n  - ai\n  - tooling\n  - outage'));
commit(nico.doc, 'Nico: status recorded, research');

advance(20);
// An agent on Nico's machine rewrites the whole file on disk, Windows line endings, adds a section.
const agentFile = (projectMd(nico.doc) + '\n## Sponsor slot\n\nG2I read at 2:10.\n')
  .replace('- angry face', '- angry face, red background')
  .replace(/\n/g, '\r\n');
const hashBefore = sha(projectMd(nico.doc));
const opsBefore = nico.doc.opCount();
applyMarkdown(nico.doc, agentFile);
commit(nico.doc, 'agent: Claude Code via Nico — add sponsor section');
const opsAdded = nico.doc.opCount() - opsBefore;
ok(opsAdded < 60, `Agent's full-file rewrite (CRLF) became ${opsAdded} ops, not a full replace (file is ${agentFile.length} chars)`);
ok(sha(projectMd(nico.doc)) !== hashBefore, 'Projection changed after agent edit');
ok(!projectMd(nico.doc).includes('\r'), 'Line endings normalised (no CRLF in the doc)');

section('3. Reconnect: Ana first, then Nico');
advance(1);
const rA = reconnect(ana);
const rN = reconnect(nico);
ana.pull();
const fa = projectMd(ana.doc), fn = projectMd(nico.doc), fs = projectMd(server);
ok(fa === fn && fn === fs, 'All three replicas converge to the same Markdown');
console.log('\n--- merged file ---\n' + fn + '--- end ---\n');
const p = parseMd(fn);
ok(p.props.tags.join(',') === 'ai,notion,outage,tooling', `Concurrent tag adds both kept: ${p.props.tags}`);
ok((fn.match(/Sponsor slot/g) || []).length === 1 && (fn.match(/## Research/g) || []).length === 1, 'No duplicated sections');
ok(fn.includes('Intro: how one Notion workspace'), "Ana's intro edit survived");
ok(fn.includes('angry face, red background'), "Agent's thumbnail edit survived");
console.log('Notion sentence after both rewrote it:', JSON.stringify(fn.match(/## Research\n\n(.*)/)[1]));
const conflicts = [...rA.propConflicts, ...rN.propConflicts];
ok(conflicts.some((c) => c.key === 'status'), `Same-key conflict detected: ${JSON.stringify(conflicts)}`);
ok(rN.overlappingLines.length > 0, `Overlapping body edit detected on base lines ${rN.overlappingLines}`);
ok(rA.overlappingLines.length === 0, 'Ana reconnecting first saw no overlap (server had nothing new yet)');

section('4. History, grouped by author');
const changes = [...server.getAllChanges().values()].flat().sort((a, b) => a.timestamp - b.timestamp);
for (const c of changes) console.log(new Date(c.timestamp * 1000).toISOString().slice(0, 16), `peer ${c.peer}`, c.message);
ok(changes.every((c) => c.message && c.timestamp > 0), 'Every change keeps its author message and its offline-time timestamp');
const statusWinner = parseMd(fn).props.status;
console.log(`status kept: "${statusWinner}" — Nico's edit was later in wall-clock time (${'recorded'})`);

section('5. Partial restore as a forward edit');
const old = server.forkAt(rN.preMergeFrontiers); // Nico's pre-merge state
const oldSentence = projectMd(old).match(/## Research\n\n(.*)/)[1];
applyMarkdown(nico.doc, projectMd(nico.doc).replace(/(## Research\n\n)(.*)/, `$1${oldSentence}`));
commit(nico.doc, 'Nico: restore Research paragraph from before merge');
nico.push(); ana.pull();
ok(projectMd(ana.doc).includes(oldSentence) && projectMd(ana.doc).includes('Sponsor slot'), `Restored one paragraph ("${oldSentence}"), everything else kept`);

section('6. The duplication trap (what the prototype did)');
const x = newPeer(7), y = newPeer(8);
applyMarkdown(x, initial); commit(x, 'x seeds');
applyMarkdown(y, initial); commit(y, 'y seeds');
x.import(y.export({ mode: 'update' }));
const dup = (projectMd(x).match(/## Research/g) || []).length;
ok(dup === 2, `Two devices seeding the same file independently -> body appears ${dup}x (expected failure, shows why one creator is needed)`);

section('7. Delete on one side, edit on the other');
// File deletion lives in a vault manifest, not in the doc; the doc itself keeps the edit.
console.log('n/a in a per-file doc: needs the manifest spike');
