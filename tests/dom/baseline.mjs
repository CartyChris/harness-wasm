// "Nothing removed or broken": every feature, setting, label and saved-data
// shape of the Nov 13 2026 build (commit 5d476ae), checked against any packed
// build. Run it on the old file and the new one; both must pass.
//
//   node tests/dom/baseline.mjs [path/to/harness.html]
//
// The list mirrors docs/FEATURES.md. Pixels and layout live in tests/e2e.
import { boot, makeProfile, reporter, sleep } from './harness.mjs';
import { startMock } from '../e2e/mock-proxy.mjs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const HTML = process.argv[2] || join(ROOT, 'dist', 'harness.html');
const PORT = Number(process.env.DOM_PORT || 8871);
const ORIGIN = 'http://127.0.0.1:' + PORT;
const { check, done } = reporter('baseline');
const { server, requests } = await startMock(PORT, HTML);
const SETTINGS = JSON.stringify({ base_url: ORIGIN, token: 'demo-token' });
const open = (p, o = {}) => boot(HTML, p, { url: ORIGIN + '/', ...o });
const idle = (a) => a.until(() => !a.$('button[aria-label="Stop"]') && a.$('.turn-foot'), 'turn to settle');
const send = async (a, text) => { await a.fill('.composer-input', text); await a.click('.send-btn'); };
const newChat = (a) => a.click('.topbar button[aria-label="New chat"]');
const users = (body) => body.messages.filter((m) => m.role === 'user').map((m) => m.content);
const last = () => requests[requests.length - 1].body;

// ---------------------------------------------------------------- first run
{
  const a = await open(makeProfile());
  check('first run: default model is x-ai/grok-4.7', a.$('.model-name').textContent.trim() === 'grok-4.7');
  check('first run: 4 starter prompts', ['Build a tip calculator', 'Write a Rust function', 'Explain this harness', 'Plan a weekend trip'].every((t) => a.byText('.suggest-label', t)));
  check('first run: connect banner', !!a.$('.banner-connect'));
  check('first run: boot shell removed', !a.$('#shell'));
  await a.click('.banner-connect');
  check('first run: banner opens settings', !!a.$('#access-token'));
  await a.fill('input[type="url"]', ORIGIN + '/');
  await a.fill('#access-token', 'demo-token');
  await a.click(a.byText('.sheet button', 'Test proxy'));
  await a.until(() => /Proxy is up/.test(a.$('.health-note')?.textContent || ''), 'health note');
  check('settings: Test proxy reports health', true);
  await a.click(a.byText('.sheet button', 'Load list'));
  await a.until(() => a.$$('#model-ids option').length === 3, 'model list');
  check('settings: Load list fills the model ids and keeps the lock', /3 models/.test(a.$('.sheet').textContent) && a.$('input[list="model-ids"]').value === 'x-ai/grok-4.7');
  await a.fill('input[list="model-ids"]', 'openai/gpt-5');
  await a.click('.sheet-foot .primary-btn');
  check('settings: Save stores URL (slash trimmed), token and model', a.ls('harness.settings') === SETTINGS && a.ls('harness.model') === 'openai/gpt-5' && a.$('.model-name').textContent.trim() === 'gpt-5');
  check('settings: banner clears once connected', !a.$('.banner-connect') && !a.$('.overlay'));
  check('first run: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
}

// ------------------------------------------------------ the agent tool loop
const p = makeProfile({ 'harness.settings': SETTINGS });
let a = await open(p);
check('chips: tokens and events are labelled', /tok$/.test(a.$('button[aria-label="Context"]').textContent.trim()) && /^\d+ events?$/.test(a.$('button[aria-label="Event log"]').textContent.trim()));
const from = requests.length;
await a.click(a.$$('.suggest')[0]);
await a.until('.approve');
const first = requests[from].body;
const names = (first.tools || []).map((t) => t.function.name);
check('request: original six tools offered', ['list_files', 'read_file', 'search_files', 'write_file', 'edit_file', 'delete_file'].every((n) => names.includes(n)), names.join());
check('request: streams from the locked model', first.model === 'x-ai/grok-4.7' && first.stream === true);
check('request: system prompt carries the workspace map', first.messages[0].role === 'system' && /Workspace/.test(first.messages[0].content));
check('request: sends the access token, never a key', requests[from].auth === 'Bearer demo-token' && !JSON.stringify(first).includes('sk-or-'));
check('approval: write waits in Ask mode', /Needs approval/.test(a.$('.act[data-status="ask"] .act-badge').textContent));
check('approval: proposed diff before Allow, collapsed, no Undo', /will create/i.test(a.$('.approve .diff-head').textContent) && !!a.$('.approve .show-all') && !a.$('.approve .undo-btn') && a.$$('.diff:not(.is-proposed)').length === 0);
await a.click('.approve .show-all');
check('approval: Show all expands the diff', a.$$('.approve .diff .dl').length >= 23);
check('approval: three answers', ['Allow once', 'Always allow', 'Deny'].every((t) => a.byText('.approve button', t)));
await a.click('.approve-btn.yes');
await a.until(() => a.$$('.act').length === 2 && a.$('.approve'), 'second approval');
check('approval: edit shown as a line diff', /will edit/i.test(a.$('.approve .diff-head').textContent) && a.$('.approve .dl.del').textContent.includes('value="18"') && a.$('.approve .dl.add').textContent.includes('value="20"'));
await a.click('.approve-btn.always');
await a.until('.turn-meta');
check('loop: text, two tool cards, closing text, 3 requests', a.$$('.timeline .act').length === 2 && requests.length - from === 3 && /Done\./.test(a.$$('.msg-assistant .md').at(-1).textContent));
check('loop: history is system,user,assistant,tool,assistant,tool', last().messages.map((m) => m.role).join() === 'system,user,assistant,tool,assistant,tool');
check('loop: Always allow is saved per tool', /"edit_file":"allow"/.test(a.ls('harness.rules') || ''));
check('reply: meta shows model, steps, tools, mode', /grok-4\.7 · 3 steps · 2 tools · Ask/.test(a.$('.turn-meta').textContent), a.$('.turn-meta').textContent);
await a.click('.copy-btn');
await a.until('.toast');
check('reply: Copy copies text only, with a toast', a.clipboard.text.startsWith("I'll build it") && a.clipboard.text.includes('Done. **index.html**') && !a.clipboard.text.includes('"content"') && /Copied/.test(a.$('.toast').textContent));
await a.click('.timeline .act .act-head');
check('tool card: opens to Action and Observation', /Action/.test(a.$('.act.is-open .act-body').textContent) && /Observation/.test(a.$('.act.is-open .act-body').textContent) && a.$('.act.is-open .act-body').textContent.includes('created index.html'));
check('undo: only the newest edit of a file', a.$$('.undo-btn').length === 1);
await a.click('.undo-btn');
await a.until('.note');
check('undo: note appears, earlier edit becomes undoable', a.$('.note').textContent.includes('Undid edit to index.html') && a.$$('.undo-btn').length === 1);

// ----------------------------------------------------------- context + log
await a.click('button[aria-label="Context"]');
check('context: repo map, files, next request, system prompt', a.$('.ctx-pre').textContent.startsWith('index.html') && a.$('.ctx-pre').textContent.includes('<title>Tip</title>') && !!a.$('.ctx-file') && !!a.$('.ctx-msg.role-system') && /You are Harness/.test(a.$('.ctx-details').textContent) && !!a.$('.ctx-bar span'));
await a.click('.ctx-file .mini-btn');
check('preview: HTML only in a sandboxed iframe', a.$('iframe.artifact-frame').getAttribute('sandbox') === 'allow-scripts' && a.$('iframe.artifact-frame').getAttribute('srcdoc').includes('value="18"'));
await a.click(a.byText('.artifact-sheet button', 'Source'));
check('preview: Source shows the undone file', a.$('.artifact-pre').textContent.includes('value="18"') && !a.$('.artifact-pre').textContent.includes('value="20"'));
check('preview: full screen and Copy are there', !!a.$('.full-btn') && !!a.byText('.artifact-sheet button', 'Copy'));
await a.click('.full-btn');
check('preview: full screen toggles', a.$('.artifact-sheet').classList.contains('is-full'));
await a.click('.artifact-sheet button[aria-label="Close"]');
await a.click('button[aria-label="Event log"]');
const kinds = a.$$('.ev-kind').map((e) => e.textContent);
check('event log: every durable event kind', ['user/message', 'turn/start', 'assistant/message', 'tool/decision', 'tool/result', 'turn/end', 'edit/undo'].every((k) => kinds.includes(k)));
const seqs = a.$$('.ev-seq').map((e) => Number(e.textContent.slice(1)));
check('event log: numbered without gaps, newest first', seqs.every((s, i) => s === seqs.length - i));
await a.click(a.byText('.log-sheet button', 'Copy JSON'));
await sleep(20);
check('event log: Copy JSON', Array.isArray(JSON.parse(a.clipboard.text)));
await a.click('.log-sheet button[aria-label="Close"]');
check('overlays: unmount on close', !a.$('.overlay'));

// ------------------------------------------------- approval modes + rules
await a.click('button[aria-label="Approval mode"]');
check('mode menu: Read-only, Ask, Auto', ['Read-only', 'Ask', 'Auto'].every((t) => a.byText('.menu-title', t)));
await a.click(a.$$('.menu-item').find((m) => /Read-only/.test(m.textContent)));
check('mode: saved and shown on the chip', a.ls('harness.mode') === 'read-only' && /Read-only/.test(a.$('.mode-chip').textContent));
await a.click('.model-chip');
check('settings: token masked, Show/Hide', a.$('#access-token').type === 'password');
await a.click('.pw-toggle');
check('settings: Show reveals the token', a.$('#access-token').type === 'text');
await a.click('.pw-toggle');
const eff = (t) => a.$(`.perm-row[data-tool="${t}"] .perm-eff`).textContent;
check('rules: read-only blocks writes over any rule', /Deny/.test(eff('write_file')) && /Deny/.test(eff('edit_file')));
await a.click(a.byText('.mode-seg .seg-btn', 'Ask'));
check('rules: a rule beats the mode', /Allow \(rule\)/.test(eff('edit_file')) && /Ask \(mode\)/.test(eff('write_file')));
check('rules: Default/Allow/Ask/Deny per tool', ['Default', 'Allow', 'Ask', 'Deny'].every((l) => a.$(`button[aria-label="delete_file: ${l}"]`)));
await a.click('button[aria-label="delete_file: Deny"]');
check('rules: Deny is saved', /"delete_file":"deny"/.test(a.ls('harness.rules')));
await a.click('button[aria-label="delete_file: Default"]');
await a.click('button[aria-label="Workspace tools"]');
check('tools switch: off is saved', a.ls('harness.tools') === 'off');
await a.click('button[aria-label="Workspace tools"]');
check('tools switch: on is saved', a.ls('harness.tools') === 'on');

// ------------------------------------------------------- export and import
await a.click('.export-btn');
await sleep(30);
const exported = await a.downloads.at(-1).blob.text();
const ex = JSON.parse(exported);
check('export: chats with events, no token or URL', ex.format === 'harness-chats' && ex.version === 1 && ex.sessions[0].events.length > 3 && !exported.includes('demo-token') && !exported.includes(ORIGIN) && a.downloads.at(-1).name === 'harness-chats.json');
const poisoned = JSON.parse(exported);
poisoned.sessions[0].id = 's-poison';
poisoned.sessions[0].title = 'Poisoned';
poisoned.sessions[0].events[0].text = 'my key ' + ['sk', '-or-', 'v1-', '0123456789abcdef0123456789'].join('');
await a.setFile('.import-btn input[type=file]', [new Blob([JSON.stringify(poisoned)])]);
await a.until('.data-status.is-err');
check('import: key-shaped file refused, nothing saved', /^Import refused/.test(a.$('.data-status').textContent) && !a.ls('harness.sessions').includes('Poisoned'));
await a.click('.sheet button[aria-label="Close"]');

// ---------------------------------------- delete approval, pause, retry
await send(a, 'Please delete index');
await a.until('.approve');
check('approval: delete preview names the whole file', /Deletes the whole file · 23 lines/.test(a.$('.approve .dl.del.whole').textContent));
await a.click('.approve-btn.no');
await idle(a);
await a.until(() => /left index\.html/.test(a.$$('.msg-assistant').at(-1).textContent));
check('approval: Deny keeps the file and tells the model', /Denied/.test(a.$$('.act-badge').at(-1).textContent) && last().messages.some((m) => m.role === 'tool' && /not allowed/.test(m.content)));

await newChat(a);
await send(a, 'Tell me a slow story');
await a.until('.pause-chip');
await a.until(() => (a.$('.live .md')?.textContent || '').length > 30, 'some text');
await a.click('.pause-chip');
await a.until('.turn-status.is-paused');
const paused = a.$('.msg-assistant .md').textContent;
check('pause: keeps the text, offers one Resume', paused.length > 20 && a.$$('.resume-chip').length === 1);
const r0 = requests.length;
await a.click('.resume-chip');
await a.until('.turn-meta');
const ut = users(requests[r0].body);
check('resume: continues in the same reply, prompt not repeated', ut.filter((t) => t === 'Tell me a slow story').length === 1 && /^Continue your previous reply/.test(ut.at(-1)) && a.$('.msg-assistant .md').textContent.startsWith(paused.trim().slice(0, 30)) && /The end\./.test(a.$('.msg-assistant .md').textContent));

await newChat(a);
await send(a, 'Another slow story please');
await a.until('.live.has-text');
await sleep(200);
await a.click('.send-btn.is-stop');
await a.until('.retry-btn');
check('stop: partial kept, Retry offered', /partial reply kept/.test(a.$('.turn-status').textContent));
const r1 = requests.length;
await a.click('.retry-btn');
await a.until(() => requests.length > r1, 'retry request');
check('retry: prompt sent once, old attempt dropped', users(requests[r1].body).length === 1 && !requests[r1].body.messages.some((m) => m.role === 'assistant'));
await a.until('.live.has-text');
await a.click('.send-btn.is-stop');
await a.until('.retry-btn');

// ------------------------------------------------------- reload recovery
await newChat(a);
await send(a, 'One more slow story');
await a.until(() => (a.$('.live .md')?.textContent || '').length > 20, 'some text');
await sleep(1300);
await a.close();
a = await open(p);
await a.until('.turn-status.is-paused');
check('reload: a running turn comes back paused with its text', a.$('.msg-assistant .md').textContent.length > 10 && /page reloaded/.test(a.$('.turn-status').textContent) && a.$$('.resume-chip').length === 1);
await a.close();
const crash = JSON.parse(p.local.get('harness.sessions'));
const t = Date.now();
crash.unshift({ id: 's-crash', title: 'Crash test', updated_at: t, messages: [], events: [
  { seq: 1, at: t, kind: 'user/message', id: 'u-crash', text: 'Write a haiku about rain' },
  { seq: 2, at: t, kind: 'turn/start', turn: 't-crash', model: 'x-ai/grok-4.7', mode: 'ask' },
] });
p.local.set('harness.sessions', JSON.stringify(crash));
p.local.set('harness.live', JSON.stringify({ session: 's-crash', turn: 't-crash', step: 1, text: 'Soft rain on the roof,' }));
a = await open(p);
await a.until('.banner-note');
check('crash: the checkpoint restores the text as paused', a.$('.msg-assistant .md').textContent.includes('Soft rain on the roof,') && /reload/.test(a.$('.banner-note').textContent));
await a.click(a.byText('.banner-note button', 'Dismiss'));
check('notes: Dismiss clears them', !a.$('.banner-note'));

// -------------------------------------------------------------- markdown
await newChat(a);
await send(a, 'Show me what markdown looks like');
await a.until('.turn-meta');
check('markdown: heading, list, table, code card, link', !!a.$('.md-h2') && a.$$('.md ul li').length === 3 && !!a.$('.md table th') && !!a.$('.codecard') && a.$('.md a').getAttribute('href') === 'https://example.com' && a.$('.md a').getAttribute('rel') === 'noopener noreferrer');
check('markdown: raw HTML stays text', !a.$('.md img') && a.$('.md').textContent.includes('<img src=x onerror=alert(1)>'));
await a.click('.code-copy');
await sleep(20);
check('code: Copy copies exactly the code', a.clipboard.text === 'fn main() {\n    println!("hello from the harness");\n}');
await a.click(a.byText('.codecard button', 'Open'));
check('code: Open shows the artifact sheet', !!a.$('.artifact-pre'));
await a.click('.artifact-sheet button[aria-label="Close"]');
const r2 = requests.length;
await a.click('.regen-btn');
await a.until(() => requests.length > r2 && a.$('.turn-meta') && !a.$('button[aria-label="Stop"]'), 'regenerated');
check('regenerate: one prompt, old reply dropped', a.$$('.msg-user').length === 1 && users(requests[r2].body).length === 1 && a.$$('.msg-assistant').length === 1);

// ------------------------------------------------------------- sessions
await a.click('button[aria-label="Sessions"]');
const rows = a.$$('.drawer .session-row').length;
check('drawer: lists every chat with counts', rows >= 6 && /message/.test(a.$('.session-meta').textContent));
await a.click(a.$('.drawer .session-row button[aria-label="Rename session"]'));
await a.fill('.session-rename', 'Renamed chat');
await a.key('Enter', {}, a.$('.session-rename'));
await sleep(40);
check('drawer: rename sticks', a.ls('harness.sessions').includes('Renamed chat'));
await a.click(a.$('.drawer .session-row button[aria-label="Delete session"]'));
check('drawer: delete asks first', /Delete\?/.test(a.$('.drawer .session-row button[aria-label="Delete session"]').textContent) && a.$$('.drawer .session-row').length === rows);
await a.click(a.$('.drawer .session-row button[aria-label="Delete session"]'));
await sleep(40);
check('drawer: second tap deletes', !a.ls('harness.sessions').includes('Renamed chat'));
if (!a.$('.drawer')) await a.click('button[aria-label="Sessions"]');
await a.click(a.$$('.drawer .session-open')[1]);
check('drawer: picking a chat closes it', !a.$('.drawer.is-modal') && !a.$('.overlay'));

// --------------------------------------------------------------- errors
await newChat(a);
await a.click('.model-chip');
await a.fill('#access-token', 'wrong-token');
await a.click('.sheet-foot .primary-btn');
await send(a, 'Hello?');
await a.until('.turn-status.is-err');
check('401: plain message, Retry, settings open', /Connect required/.test(a.$('.turn-status.is-err').textContent) && !!a.$('.retry-btn') && !!a.$('#access-token'));
await a.fill('#access-token', 'demo-token');
await a.fill('input[type="url"]', 'http://127.0.0.1:9');
await a.click('.sheet-foot .primary-btn');
p.online = false;
await newChat(a);
await send(a, 'Are you there?');
await a.until('.turn-status.is-err');
check('offline: plain message and Retry', /unreachable/i.test(a.$('.turn-status.is-err').textContent) && !!a.$('.retry-btn'));
p.online = true;
check('keyboard: Cmd/Ctrl+Enter sends', await (async () => {
  await newChat(a);
  await a.click('.model-chip');
  await a.fill('input[type="url"]', ORIGIN);
  await a.click('.sheet-foot .primary-btn');
  const n = requests.length;
  await a.fill('.composer-input', 'Keyboard send');
  await a.key('Enter', { metaKey: true }, a.$('.composer-input'));
  await a.until(() => requests.length > n, 'request');
  return users(last()).at(-1) === 'Keyboard send';
})());
await idle(a);
check('no script errors in the whole run', a.errors.length === 0, a.errors.join(' | '));
await a.close();

// --------------------------------------------- saved data from older builds
{
  const q = makeProfile({
    'harness.settings': SETTINGS,
    'harness.model': 'openai/gpt-4o-mini',
    'harness.mode': 'auto',
    'harness.rules': '{"per_tool":{"write_file":"deny"}}',
    'harness.tools': 'off',
    'harness.sessions': JSON.stringify([
      { id: 'old', title: 'Stage 2 chat', updated_at: 1, messages: [{ id: 'm1', type: 'user', content: 'hi there' }, { id: 'm2', type: 'assistant', content: 'hello **you**', model: 'x-ai/grok-4.7', status: 'Done' }] },
      { id: 'old', title: 'Same id', updated_at: 1, messages: [{ id: 'm1', type: 'user', content: 'second' }] },
    ]),
  });
  const b = await open(q);
  check('migration: Stage 2 chats become event logs in IndexedDB', b.$('.msg-user').textContent.includes('hi there') && !!b.$('.md .b') && (await b.idb()).some(([k, v]) => k === 's:old' && JSON.parse(v).events.length === 4));
  check('migration: colliding ids are kept apart', (await b.idb()).some(([k]) => k === 's:old-dup2'));
  check('migration: stock model moves once, with a note', b.$('.model-name').textContent.trim() === 'grok-4.7' && b.ls('harness.model_migrated') === '1' && /one-time migration/.test(b.$('.banner-note').textContent));
  check('saved prefs: mode, rules and tools switch restored', /Auto/.test(b.$('.mode-chip').textContent) && JSON.parse(b.ls('harness.rules')).per_tool.write_file === 'deny' && b.ls('harness.tools') === 'off');
  const mirror = JSON.parse(b.ls('harness.sessions'));
  check('rollback mirror: localStorage keeps text only, in the Stage 2 shape', mirror.every((s) => s.events.length === 0 && Array.isArray(s.messages)) && mirror[0].messages[1].content === 'hello **you**' && mirror[0].messages[1].type === 'assistant');
  const n = requests.length;
  await send(b, 'tools off');
  await b.until(() => requests.length > n, 'request');
  await idle(b);
  check('tools off: no tools in the request', !('tools' in last()));
  await b.close();
}
{
  const c = await open(makeProfile({ 'harness.settings': SETTINGS }));
  await c.click('.model-chip');
  await c.setFile('.import-btn input[type=file]', [new Blob([exported])]);
  await c.until('.data-status');
  check('import: an old export opens in a fresh profile', /^Imported \d+ chats? \(0 already here\)/.test(c.$('.data-status').textContent) && !!c.$('.act') && ex.sessions.every((s) => c.ls('harness.sessions').includes(JSON.stringify(s.title).slice(1, -1))));
  await c.close();
}
{
  const d = await open(makeProfile({ 'harness.settings': SETTINGS }), { beforeParse: (w) => { w.indexedDB = undefined; } });
  await send(d, 'no indexeddb');
  await d.until('.turn-meta');
  check('no IndexedDB: falls back to localStorage and says so', /IndexedDB/.test(d.$('.banner-warn')?.textContent || '') && JSON.parse(d.ls('harness.sessions'))[0].events.length > 2);
  await d.close();
}

server.close();
process.exit(done() ? 1 : 0);
