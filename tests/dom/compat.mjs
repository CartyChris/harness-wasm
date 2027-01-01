// Saved chats move between builds without loss: every earlier shipped build
// (from git history) → this build → back to the earlier one → here again.
//
//   node tests/dom/compat.mjs [path/to/harness.html]
import { boot, makeProfile, reporter, sleep } from './harness.mjs';
import { startMock, chunk, words, toolCallFrames } from '../e2e/mock-proxy.mjs';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const NEW = process.argv[2] || join(ROOT, 'dist', 'harness.html');
const OLD = { 'Stage 2': 'abe4c8b', 'Stage 3': '40e1883', 'Stage 3.1': '5d476ae' };
const { check, done } = reporter('compat');
const dir = mkdtempSync(join(tmpdir(), 'harness-compat-'));

const say = (t) => ({ delay: 1, frames: words(t).map((w) => chunk({ content: w })) });
const lastUser = (b) => b.messages.filter((m) => m.role === 'user').at(-1)?.content || '';

async function trip(name, commit, port) {
  const old = join(dir, commit + '.html');
  try {
    writeFileSync(old, execFileSync('git', ['show', commit + ':dist/harness.html'], { cwd: ROOT, maxBuffer: 1 << 26 }));
  } catch (e) {
    console.log(`SKIP ${name}: ${commit} is not in this clone (fetch the full history)`);
    return;
  }
  const mock = await startMock(port, NEW);
  const origin = 'http://127.0.0.1:' + port;
  const p = makeProfile({ 'harness.settings': JSON.stringify({ base_url: origin, token: 'demo-token' }), 'harness.mode': 'auto' });
  const open = (html) => boot(html, p, { url: origin + '/' });
  const send = async (a, t) => {
    const n = a.$$('.msg-assistant').length;
    await a.fill('.composer-input', t);
    await a.click('.send-btn');
    await a.until(() => a.$$('.msg-assistant').length > n && !a.$('button[aria-label="Stop"]') && !a.$('button[aria-label="Cancel"]') && !/is-streaming/.test(a.$('.app')?.className || ''), 'reply to ' + t);
    await sleep(40);
  };
  const shown = (a) => a.$('.thread').textContent;
  mock.script = (b) => {
    const tools = b.messages.slice(b.messages.map((m) => m.role).lastIndexOf('user') + 1).filter((m) => m.role === 'tool').length;
    if (/write a file/.test(lastUser(b)) && tools === 0 && b.tools) return { delay: 1, frames: toolCallFrames('call_' + Math.random().toString(36).slice(2), 'write_file', { path: 'notes.txt', content: 'kept\n' }) };
    return say('Reply to ' + lastUser(b) + '.');
  };
  try {
    let a = await open(old);
    await send(a, 'first from the old build');
    await send(a, 'write a file');
    await a.close();

    a = await open(NEW);
    check(`${name} → new: the chat opens whole`, /first from the old build/.test(shown(a)) && /Reply to first from the old build/.test(shown(a)) && a.$$('.msg-user').length === 2, shown(a).slice(0, 200));
    if (name !== 'Stage 2') check(`${name} → new: its workspace is there`, /1/.test(a.$('.files-chip').textContent));
    // Use what only the new build knows: a file by hand, an edit of an
    // earlier message (everything after it is set aside), a pin.
    await a.click('button[aria-label="Sessions"]');
    await a.click('button[aria-label="Pin session"]');
    await a.click('.drawer button[aria-label="Close"]');
    await send(a, 'second, from the new build');
    await a.click(a.$$('.msg-more').at(-1));
    await a.click('.edit-btn');
    await a.fill('.composer-input', 'second, reworded');
    await a.click('.send-btn');
    await a.until(() => /Reply to second, reworded/.test(shown(a)) && !a.$('button[aria-label="Stop"]'), 'reworded reply');
    await sleep(60);
    check(`${name} → new: editing works on an old chat`, a.$$('.msg-user').length === 3 && !!a.$('.set-aside') && a.errors.length === 0, a.errors.join(' | '));
    await a.close();

    a = await open(old);
    check(`${name} ← new: the old build still opens it`, /first from the old build/.test(shown(a)) && /second, reworded/.test(shown(a)), shown(a).slice(0, 300));
    if (name === 'Stage 2') {
      // That build numbers its messages from 1 again on every page load, so
      // its second visit overwrites its own first reply. Not ours to test.
      await a.close();
      mock.server.close();
      return;
    }
    await send(a, 'third, back in the old build');
    check(`${name} ← new: and can go on`, /Reply to third/.test(shown(a)) && a.errors.length === 0, a.errors.join(' | '));
    await a.close();

    a = await open(NEW);
    await sleep(50);
    const text = shown(a);
    check(`${name} → new again: nothing lost`, ['first from the old build', 'second, reworded', 'third, back in the old build', 'Reply to third'].every((t) => text.includes(t)), text.slice(0, 400));
    const rec = (await a.idb()).filter(([k]) => k.startsWith('s:')).map(([, v]) => JSON.parse(v));
    check(`${name} → new again: one chat, not two`, rec.length === 1 && a.$$('.msg-user').length >= 4, rec.length + ' chats');
    await a.close();
  } catch (e) {
    check(name + ': ran to the end', false, String(e && e.stack).split('\n').slice(0, 4).join(' / '));
  }
  mock.server.close();
}

await Promise.all(Object.entries(OLD).map(([name, commit], i) => trip(name, commit, 8950 + i)));
process.exit(done() ? 1 : 0);
