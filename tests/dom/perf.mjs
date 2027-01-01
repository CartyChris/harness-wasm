// Speed check in Node (jsdom + the real wasm). Numbers are for comparing two
// builds on one machine, not for quoting as phone timings.
//
//   node tests/dom/perf.mjs <build.html> [more builds...]
import { boot, makeProfile, sleep } from './harness.mjs';
import { startMock } from '../e2e/mock-proxy.mjs';
import { statSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { readFileSync } from 'node:fs';

const PORT = Number(process.env.DOM_PORT || 8873);
const ORIGIN = 'http://127.0.0.1:' + PORT;
const med = (xs) => xs.slice().sort((a, b) => a - b)[xs.length >> 1];
const cpu = () => process.cpuUsage().user / 1000;

// A phone-sized worst case: 30 chats, one with a long history and big files.
function heavyProfile() {
  const sessions = [];
  for (let n = 0; n < 30; n++) {
    const events = [];
    const add = (e) => events.push({ seq: events.length + 1, at: 1, ...e });
    for (let i = 0; i < (n === 0 ? 150 : 12); i++) {
      add({ kind: 'user/message', id: `u${n}-${i}`, text: 'Question ' + i + ' about the project' });
      add({ kind: 'turn/start', turn: `t${n}-${i}`, model: 'x-ai/grok-4.7', mode: 'auto' });
      if (i % 6 === 0) {
        const id = `c${n}-${i}`;
        const content = ('const row = "' + i + '";\n').repeat(900);
        add({ kind: 'assistant/message', turn: `t${n}-${i}`, step: 1, text: '', tool_calls: [{ id, name: 'write_file', arguments: JSON.stringify({ path: `f${i % 5}.js`, content }) }], partial: false });
        add({ kind: 'tool/decision', turn: `t${n}-${i}`, call_id: id, allow: true, by: 'policy' });
        add({ kind: 'tool/result', turn: `t${n}-${i}`, call_id: id, name: 'write_file', ok: true, output: 'created', edit: { path: `f${i % 5}.js`, before: null, after: content } });
      }
      add({ kind: 'assistant/message', turn: `t${n}-${i}`, step: 2, text: '## Answer ' + i + '\n\nSome **bold** text with `code` and a list:\n\n- one\n- two\n- three\n', partial: false });
      add({ kind: 'turn/end', turn: `t${n}-${i}`, outcome: { status: 'done' } });
    }
    sessions.push({ id: 's' + n, title: 'Chat ' + n, updated_at: 1000 - n, messages: [], events });
  }
  return makeProfile({ 'harness.settings': JSON.stringify({ base_url: ORIGIN, token: 'demo-token' }), 'harness.sessions': JSON.stringify(sessions) });
}

for (const file of process.argv.slice(2)) {
  const { server } = await startMock(PORT, file);
  const seed = { 'harness.settings': JSON.stringify({ base_url: ORIGIN, token: 'demo-token' }) };
  const starts = [];
  for (let i = 0; i < 5; i++) {
    const a = await boot(file, makeProfile(seed), { url: ORIGIN });
    starts.push(a.bootMs);
    await a.close();
  }
  const streams = [];
  for (let i = 0; i < 3; i++) {
    const a = await boot(file, makeProfile(seed), { url: ORIGIN });
    await a.fill('.composer-input', 'long essay 3000');
    const c0 = cpu();
    await a.click('.send-btn');
    await a.until('.turn-meta', 'stream end', 60000);
    streams.push(cpu() - c0);
    await a.close();
  }
  const heavy = heavyProfile();
  const h0 = await boot(file, heavy, { url: ORIGIN }); // migrates
  await sleep(300);
  await h0.close();
  let c = cpu();
  const h = await boot(file, heavy, { url: ORIGIN });
  const heavyBoot = cpu() - c;
  c = cpu();
  await h.fill('.composer-input', 'hello again');
  await h.click('.send-btn');
  await h.until(() => h.$('button[aria-label="Stop"]'), 'start');
  await h.until(() => !h.$('button[aria-label="Stop"]'), 'end', 60000);
  await sleep(50);
  const heavyTurn = cpu() - c;
  c = cpu();
  for (const ch of 'typing in the box') await h.fill('.composer-input', ch);
  const typing = cpu() - c;
  const nodes = h.$$('*').length;
  await h.close();
  const html = readFileSync(file);
  console.log(JSON.stringify({
    file: file.split('/').slice(-2).join('/'), bytes: statSync(file).size, gz: gzipSync(html).length,
    start_ms: Math.round(med(starts)), stream3000_cpu_ms: Math.round(med(streams)),
    heavy_start_cpu_ms: Math.round(heavyBoot), heavy_turn_cpu_ms: Math.round(heavyTurn), heavy_typing_cpu_ms: Math.round(typing), heavy_nodes: nodes,
  }));
  server.closeAllConnections();
  await new Promise((r) => server.close(r));
}
process.exit(0);
