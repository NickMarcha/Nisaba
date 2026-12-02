// Why did the earlier status edit win? Loro map LWW is ordered by Lamport clock, not wall clock.
import { newPeer } from './lib.js';
const s = newPeer(100), a = newPeer(1), b = newPeer(2);
s.getMap('props').set('status', 'to stream'); s.commit();
a.import(s.export({ mode: 'snapshot' })); b.import(s.export({ mode: 'snapshot' }));
for (let i = 0; i < 50; i++) a.getText('body').insert(0, 'x'); a.commit();      // Ana typed a lot
a.getMap('props').set('status', 'in progress'); a.commit({ timestamp: 1000 });   // earlier
b.getMap('props').set('status', 'recorded'); b.commit({ timestamp: 9000 });      // later
a.import(b.export({ mode: 'update' })); b.import(a.export({ mode: 'update' }));
console.log('winner:', a.getMap('props').get('status'), '| same on both:', a.getMap('props').get('status') === b.getMap('props').get('status'));
