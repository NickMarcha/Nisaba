# Spike: Loro for offline merge (2026-12-02)

Throwaway test of Loro 1.19.1 (`loro-crdt` in Node) as the CRDT for Nisaba. One Loro doc per Markdown file: a text for the body, a map for scalar properties, one map per list property. The `.md` file is generated from the doc.

```
npm install
node scenario.js          # two people offline for days + agent rewrite, then reconnect
node variant-line.js      # same-sentence rewrite: char-level vs line-level import
node variant-lww.js       # which value wins when two people set the same property
node --expose-gc scale.js 5000
```

## Results

| Check | Result |
|---|---|
| Replicas converge after days offline | Pass |
| Re-importing our own generated file creates no edits | Pass (echo is a no-op even without hashes) |
| Agent rewrites the whole file on disk with CRLF line endings | Pass: became 52 small edits, line endings normalised |
| Concurrent tag additions | Pass: both kept |
| Edits to different paragraphs, agent's new section | Pass: all kept, nothing duplicated |
| Same property set differently on both sides | Detected and reportable |
| Both sides edited the same paragraph | Detected (overlapping lines) |
| History keeps author message and the real offline timestamp per change | Pass |
| Restore one paragraph from before the merge as a new edit | Pass |
| Two devices each create the doc from the same file | Body doubled (expected; confirms the one-creator rule) |

## Problems found

1. **Character-level import mangles concurrent rewrites.** Both people rewrote the same sentence; importing their files with `text.update` (char diff) produced `Notion went down mid-recorcrashed while I wasng,wice.` With `text.updateByLine` the result is both sentences, one per line, which a reader can fix. Rule: edits from disk, agents and git are imported line by line. Keystrokes from the editor are fine as they are.
2. **Property "last write wins" is not by time.** Loro orders concurrent map writes by Lamport clock, so the person with more edits in their history wins, not the person who edited last. Either accept it and rely on the conflict notice, or store `{value, at}` per key and resolve by wall-clock time in the app.

## Scale (5,000 notes, ~1.8 KB each, 31 edit sessions of history each)

| Measure | Value |
|---|---|
| Markdown total | 8.9 MB |
| Loro snapshots with full history | 4.5 MB (0.5x the Markdown) |
| Load all 5,000 into memory | 1.7 s, +47 MB RSS |
| Write all 5,000 back to Markdown | 3.9 s (would be incremental in practice) |
| Open a note as of its first version | 16 ms |
| Browser download (WASM) | 4.0 MB raw, 1.3 MB gzip |

## Not tested here

- `loro-codemirror` in a real editor (cursors, undo, typing latency)
- A sync server over the network, auth, a vault manifest (renames, deletes vs edits)
- Browser storage (IndexedDB/OPFS), multiple tabs, Safari
- Desktop shell on Linux
