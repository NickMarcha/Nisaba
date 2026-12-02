// Same concurrent-rewrite case, but importing external/whole-file edits line by line instead of char by char.
import { newPeer, commit } from './lib.js';
const base = '## Research\n\nNotion died during filming today.\n\nOther paragraph.\n';
function run(mode) {
  const s = newPeer(100), a = newPeer(1), b = newPeer(2);
  s.getText('body').insert(0, base); s.commit();
  a.import(s.export({ mode: 'snapshot' })); b.import(s.export({ mode: 'snapshot' }));
  const up = (d, txt) => mode === 'line' ? d.getText('body').updateByLine(txt) : d.getText('body').update(txt);
  up(a, base.replace('Notion died during filming today.', 'Notion went down mid-recording, twice.')); a.commit();
  up(b, base.replace('Notion died during filming today.', 'Notion crashed while I was filming.')); b.commit();
  a.import(b.export({ mode: 'update' }));
  return a.getText('body').toString();
}
console.log('char-level:\n' + run('char'));
console.log('line-level:\n' + run('line'));
