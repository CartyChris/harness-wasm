// Checks for what Stage 4 added, on the packed build in jsdom.
//
//   node tests/dom/features.mjs [path/to/harness.html]
//
// Groups run side by side, each with its own mock proxy and profile.
import { boot, makeProfile, reporter, sleep } from './harness.mjs';
import { startMock, chunk, words, toolCallFrames } from '../e2e/mock-proxy.mjs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const HTML = process.argv[2] || join(ROOT, 'dist', 'harness.html');
const { check, done } = reporter('features');
let port = Number(process.env.DOM_PORT || 8900);

const say = (text, delay = 4) => ({ delay, frames: words(text).map((w) => chunk({ content: w })) });
const call = (name, args, id = 'call_' + name + '_' + Math.random().toString(36).slice(2, 8)) => ({ delay: 2, frames: toolCallFrames(id, name, args) });
const usage = (plan, u) => ({ ...plan, frames: [...plan.frames, 'data: ' + JSON.stringify({ choices: [], usage: u }) + '\n\n'] });
const turnTools = (b) => b.messages.slice(b.messages.map((m) => m.role).lastIndexOf('user') + 1).filter((m) => m.role === 'tool');
const text = (c) => (typeof c === 'string' ? c : (c || []).filter((p) => p.type === 'text').map((p) => p.text).join(''));
const lastUser = (b) => text(b.messages.filter((m) => m.role === 'user').at(-1)?.content);

async function group(name, fn, { seed = {}, width, height, dark } = {}) {
  const mine = port++;
  const mock = await startMock(mine, HTML);
  const origin = 'http://127.0.0.1:' + mine;
  const profile = makeProfile({ 'harness.settings': JSON.stringify({ base_url: origin, token: 'demo-token' }), ...seed });
  if (dark === false) profile.dark = false;
  const open = async () => {
    const a = await boot(HTML, profile, { url: origin + '/', width, height });
    a.send = async (t) => { await a.fill('.composer-input', t); await a.click('.send-btn:not(.is-stop)'); };
    a.idle = () => a.until(() => !a.$('button[aria-label="Stop"]') && a.$('.turn-foot'), 'turn to settle');
    a.newChat = () => a.click('.topbar button[aria-label="New chat"]');
    a.cmd = async (c) => { await a.fill('.composer-input', c); await a.key('Enter', { metaKey: true }, a.$('.composer-input')); };
    a.last = () => mock.requests.at(-1).body;
    a.events = async () => { await sleep(30); return (await a.idb()).filter(([k]) => k.startsWith('s:')).map(([, v]) => JSON.parse(v)); };
    return a;
  };
  try {
    await fn({ open, mock, origin, profile });
  } catch (e) {
    check(name + ': ran to the end', false, String(e && e.stack).split('\n').slice(0, 4).join(' / '));
  }
  mock.server.close();
}

const groups = [];
// ONLY="two windows" runs one group.
const add = (name, ...args) => { if (!process.env.ONLY || process.env.ONLY === name) groups.push(() => group(name, ...args)); };

// ---------------------------------------------------------- steer + queue
add('queue', async ({ open, mock }) => {
  const a = await open();
  let steps = 0;
  mock.script = (b) => {
    if (!/count the files/i.test(JSON.stringify(b.messages))) return null;
    steps++;
    if (turnTools(b).length === 0 && steps === 1) {
      return { delay: 30, frames: [...words('Let me look at what is here first, one moment please. '.repeat(3)).map((w) => chunk({ content: w })), ...toolCallFrames('call_ls', 'list_files', {})] };
    }
    return say('All counted.');
  };
  await a.send('Count the files');
  await a.until('.live.has-text');
  await a.fill('.composer-input', 'Also tell me the largest');
  await a.click('.queue-btn');
  check('queue: a message sent mid-turn waits above the box', /largest/.test(a.$('.queue').textContent) && a.$('.composer-input').value === '');
  await a.idle();
  check('queue: the running turn reads it before its next step', lastUser(mock.requests[1].body) === 'Also tell me the largest' && mock.requests.length === 2 && !a.$('.queue'));
  check('queue: shown inside the reply', /largest/.test(a.$('.msg-assistant .steer').textContent) && a.$$('.msg-user').length === 1);
  mock.script = null;
  await a.newChat();
  await a.send('Another slow story');
  await a.until('.live.has-text');
  await a.fill('.composer-input', 'keep this');
  await a.click('.queue-btn');
  await a.click('.send-btn.is-stop');
  await a.idle();
  check('queue: Stop gives waiting text back', a.$('.composer-input').value === 'keep this');
  check('queue: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});

// ------------------------------------------------ edit, set aside, branch
add('rewind', async ({ open, mock }) => {
  let a = await open();
  mock.script = (b) => say('Reply to: ' + lastUser(b));
  await a.send('First question');
  await a.idle();
  await a.send('Second question');
  await a.until(() => /Second/.test(a.$$('.msg-assistant').at(-1)?.textContent || '') && a.$$('.turn-meta').length === 2, 'second reply');
  await a.click(a.$$('.msg-more')[0]);
  await a.click('.edit-btn');
  check('edit: text is back in the box, nothing removed yet', a.$('.composer-input').value === 'First question' && !!a.$('.edit-bar') && a.$$('.msg-user').length === 2);
  await a.fill('.composer-input', 'First question, better');
  await a.click('.send-btn');
  await a.until(() => /better/.test(a.$$('.msg-assistant').at(-1)?.textContent || '') && a.$('.turn-meta'), 'new reply');
  const sent = a.last().messages.filter((m) => m.role === 'user').map((m) => m.content);
  check('edit: the model sees only the new branch', sent.join('|') === 'First question, better' && a.$$('.msg-user').length === 1);
  check('edit: what was set aside is named and kept in the log', /2 messages? set aside/.test(a.$('.set-aside').textContent) && (await a.events())[0].events.some((e) => e.text === 'Second question'), a.$('.set-aside')?.textContent);
  await a.click('.set-aside .mini-btn');
  check('edit: the set-aside part opens as its own chat', a.$$('.msg-user').length === 2 && /Second question/.test(a.$('.thread').textContent) && /\(branch\)/.test(a.$('.topbar-title').textContent));
  await a.click(a.$$('.msg-more')[1]);
  await a.click('.branch-btn');
  check('branch: copies the chat up to that message', a.$$('.msg-user').length === 1 && /First question$/.test(a.$('.msg-user .msg-text').textContent));
  await a.key('ArrowUp', {}, a.$('.composer-input'));
  check('keyboard: Up in an empty box edits the last message', a.$('.composer-input').value === 'First question' && !!a.$('.edit-bar'));
  await a.key('Escape', {}, a.$('.composer-input'));
  check('keyboard: Esc leaves the edit', !a.$('.edit-bar') && a.$('.composer-input').value === '');
  await a.close();
  a = await open();
  check('edit: survives a reload', (await a.events()).length >= 3 && a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});

// -------------------------------------------------------- plan, question
add('plan', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => {
    const t = turnTools(b);
    if (/Build it now/.test(lastUser(b))) {
      if (t.length === 0) return call('update_plan', { items: [{ text: 'Write the page', status: 'doing' }, { text: 'Check it', status: 'todo' }] });
      if (t.length === 1) return call('ask_user', { question: 'Which color?', options: ['Blue', 'Green'] });
      if (t.length === 2) return call('write_file', { path: 'a.txt', content: t[1].content });
      if (t.length === 3) return call('update_plan', { items: [{ text: 'Write the page', status: 'done' }, { text: 'Check it', status: 'done' }] });
      return say('Built.');
    }
    return t.length === 0 ? call('write_file', { path: 'x.txt', content: 'no' }) : say('The plan: 1. Write the page.');
  };
  await a.cmd('/plan make a page');
  await a.idle();
  check('plan: /plan turns it on and sends the rest', lastUser(mock.requests[0].body) === 'make a page' && /Plan/.test(a.$('.mode-chip').textContent));
  check('plan: writes are refused without asking', /plan mode/.test(turnTools(mock.requests[1].body)[0].content) && !a.$('.approve') && /Denied/.test(a.$('.act-badge').textContent));
  check('plan: the model is told to plan', /plan/i.test(mock.requests[0].body.messages[0].content));
  await a.click('.build-btn');
  await a.until('.question');
  check('plan: Approve and build turns plan mode off', !/Plan/.test(a.$('.mode-chip').textContent) && a.ls('harness.plan') === 'off');
  check('plan: the checklist sits above the box', /0 of 2/.test(a.$('.plan-count').textContent) && /Write the page/.test(a.$('.plan-now').textContent));
  check('question: options and a box for an own answer', a.$$('.answers button').map((b) => b.textContent).join() === 'Blue,Green' && !!a.$('.own-answer input'));
  await a.click(a.byText('.answers button', 'Green'));
  await a.until('.approve-btn.turn');
  check('question: the answer reaches the model and stays visible', /The user answered: Green/.test(a.last().messages.at(-1).content) && /Green/.test(a.$('.answered').textContent));
  await a.click('.approve-btn.turn');
  await a.until(() => /Built\./.test(a.$$('.msg-assistant').at(-1).textContent) && !a.$('button[aria-label="Stop"]'), 'built');
  check('plan: the checklist goes when all is done', !a.$('.plan-strip'));
  check('plan: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});

// -------------------------------------------- allow this turn, undo all
add('turn', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => {
    const n = turnTools(b).length;
    return n < 3 ? call('write_file', { path: `f${n}.txt`, content: 'line ' + n + '\n' }) : usage(say('Three files.'), { prompt_tokens: 1200, completion_tokens: 40, cost: 0.0042, prompt_tokens_details: { cached_tokens: 800 } });
  };
  await a.send('Write three files');
  await a.until('.approve-btn.turn');
  await a.click('.approve-btn.turn');
  await a.idle();
  check('approvals: one yes covers the turn', a.$$('.act[data-status="ok"]').length === 3 && mock.requests.length === 4 && !a.ls('harness.rules'));
  check('usage: tokens and cost under the reply', /1\.2k in · 40 out · \$0\.0042/.test(a.$('.turn-usage').textContent), a.$('.turn-usage')?.textContent);
  await a.click('.undo-turn-btn');
  check('undo: one tap takes back every change of the turn', a.$$('.act[data-status="undone"]').length === 3 && !a.$('.files-chip'));
  await a.send('Write three files again');
  await a.until('.approve-btn.turn');
  check('approvals: the next turn asks again', true);
  await a.click('.approve-btn.turn');
  await a.until(() => a.$$('.turn-meta').length === 2, 'second turn');
  await a.click('.files-chip');
  check('files: lists the workspace', a.$$('.file-row').length === 3);
  await a.click(a.byText('.files-foot button', 'Download all'));
  const zip = new Uint8Array(await a.downloads.at(-1).blob.arrayBuffer());
  check('files: Download all is a zip', a.downloads.at(-1).name === 'workspace.zip' && zip[0] === 0x50 && zip[1] === 0x4b);
  await a.click(a.byText('.file-acts button', 'Edit'));
  await a.fill('.file-text', 'by hand');
  await a.click(a.byText('.sheet-foot button', 'Save file'));
  check('files: an edit by hand is in the log', (await a.events())[0].ext?.some((e) => e.kind === 'workspace/edit') && /by hand/.test(a.$('.by-hand').textContent));
  await a.click(a.byText('.files-foot button', 'New file'));
  await a.fill('.file-editor input', 'AGENTS.md');
  await a.fill('.file-text', 'Always answer in French.');
  await a.click(a.byText('.sheet-foot button', 'Add file'));
  await a.setFile('.upload-input', [new File(['a,b\n1,2\n'], 'data.csv')]);
  await a.until(() => a.$$('.file-row').length === 5, 'upload');
  check('files: new file and upload', /data\.csv/.test(a.$('.files-sheet').textContent));
  await a.click(a.byText('.files-sheet .seg-btn', 'Changes'));
  check('files: Changes shows one diff per file', a.$$('.change').length === 5);
  await a.click(a.$$('.revert-btn').at(-1));
  await a.until('.toast.has-undo');
  check('files: a file can be put back', a.$$('.change').length === 4);
  await a.click('.toast button');
  check('files: and that can be undone', a.$$('.change').length === 5);
  await a.click('.files-sheet button[aria-label="Close"]');
  mock.script = null;
  await a.send('hello');
  await a.until(() => mock.requests.length === 9, 'request');
  check('context: AGENTS.md rides along', /Always answer in French/.test(a.last().messages[0].content));
  check('turn: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});

// ------------------------------------------------------------- recovery
add('retry', async ({ open, mock }) => {
  const a = await open();
  let n = 0;
  mock.script = () => (++n === 1 ? { status: 502, json: { error: 'upstream is busy', upstream_status: 429, retry_after: 1 } } : say('Made it.'));
  await a.send('hi');
  await a.until(() => /Trying again in 1 s/.test(a.$('.live-status')?.textContent || ''), 'countdown');
  check('retry: a busy model is tried again after the wait it asked for', true);
  await a.idle();
  check('retry: and the reply arrives', /Made it/.test(a.$('.msg-assistant').textContent) && n === 2);
  mock.script = () => ({ status: 502, json: { error: 'busy', upstream_status: 429, retry_after: 30 } });
  await a.newChat();
  await a.send('hi again');
  await a.until(() => /Trying again/.test(a.$('.live-status')?.textContent || ''), 'countdown');
  await a.click('.send-btn.is-stop');
  await a.idle();
  check('retry: Stop works while waiting', /Stopped/.test(a.$('.turn-status').textContent) && !!a.$('.retry-btn'));
  await a.close();
});
add('fallback', async ({ open, mock }) => {
  const a = await open();
  await a.click('.model-chip');
  await a.fill('input[aria-label="Add a fallback model"]', 'openai/gpt-5');
  a.$('.add-fallback').closest('form').dispatchEvent(new a.window.Event('submit', { bubbles: true, cancelable: true }));
  await sleep(10);
  check('fallback: saved in its order', JSON.parse(a.ls('harness.prefs')).fallbacks.join() === 'openai/gpt-5' && a.$$('.fallbacks li').length === 1);
  await a.click('.sheet button[aria-label="Close"]');
  mock.script = (b) => (b.model === 'x-ai/grok-4.7' ? { status: 502, json: { error: 'insufficient credits', upstream_status: 402 } } : turnTools(b).length ? say('From the second model.') : call('list_files', {}));
  await a.send('hi');
  await a.idle();
  check('fallback: the next model takes over for the whole turn', mock.requests.map((r) => r.body.model).join() === 'x-ai/grok-4.7,openai/gpt-5,openai/gpt-5');
  check('fallback: said in the chat, the lock stays', /grok-4\.7 failed \(insufficient credits\)\. Went on with gpt-5/.test(a.$('.fallback').textContent) && a.$('.model-name').textContent === 'grok-4.7');
  await a.close();
});
add('reconnect', async ({ open, mock }) => {
  const a = await open();
  let n = 0;
  mock.script = (b) => {
    n++;
    if (n === 1) return { ...say('The first half of the answer'), drop: true };
    return say(' and the second half.');
  };
  await a.send('hi');
  await a.until(() => n === 2, 'reconnect');
  await a.idle();
  check('reconnect: a dropped reply is picked up where it broke', /The first half of the answer and the second half\./.test(a.$('.msg-assistant .md').textContent) && /^Continue your previous reply/.test(lastUser(a.last())), a.$('.msg-assistant').textContent);
  n = 10;
  await a.click('.model-chip');
  await a.click('button[aria-label="Pick up dropped replies"]');
  await a.click('.sheet button[aria-label="Close"]');
  mock.script = () => ({ ...say('Half'), drop: true });
  await a.newChat();
  await a.send('hi');
  await a.idle();
  check('reconnect: can be switched off', /dropped/.test(a.$('.turn-status').textContent) && !!a.$('.retry-btn'));
  await a.close();
});

add('web', async ({ open, mock }) => {
  const a = await open();
  const cite = (url, title) => chunk({ content: '', annotations: [{ type: 'url_citation', url_citation: { url, title } }] });
  mock.script = () => ({ delay: 1, frames: [...words('It rained.').map((w) => chunk({ content: w })), cite('https://news.example/rain', 'Rain report'), cite('https://news.example/rain', 'Rain report'), cite('javascript:alert(1)', 'bad'), chunk({}, 'stop')] });
  await a.send('weather?');
  await a.idle();
  check('web: off unless switched on', !a.last().tools.some((t) => /^openrouter:/.test(t.type)));
  await a.cmd('/web');
  await a.send('and yesterday?');
  await a.until(() => a.$$('.msg-assistant').length === 2, 'second');
  await a.idle();
  const types = a.last().tools.map((t) => t.type);
  check('web: the search is offered next to the own tools', types.includes('openrouter:web_search') && types.includes('openrouter:web_fetch') && types.includes('function'), types.join());
  const links = [...a.$$('.msg-assistant').at(-1).querySelectorAll('.sources a')];
  check('web: cited pages are listed once, unsafe ones never', links.length === 1 && links[0].href === 'https://news.example/rain' && /noopener/.test(links[0].rel), links.map((l) => l.href).join());
  await a.close();
});
add('many files', async ({ open, mock }) => {
  const a = await open();
  const files = [['index.html', '<link rel="stylesheet" href="s.css"><h1>Hi</h1><script defer src="app.js"></script>'], ['s.css', 'h1{color:red}'], ['app.js', 'document.title = "one"']];
  const write = (fs) => ({ delay: 1, frames: fs.flatMap(([path, content], i) => toolCallFrames('w' + Math.random(), 'write_file', { path, content }, i)) });
  await a.click('.mode-chip');
  await a.click(a.byText('.menu-item', /^Auto/));
  mock.script = (b) => { const n = turnTools(b).length; return n < files.length ? write([files[n]]) : say('ok'); };
  await a.send('make it');
  await a.idle();
  await a.click('.files-chip');
  await a.click(a.$$('.files-sheet .file-row').find((r) => /index\.html/.test(r.textContent)).querySelector('.mini-btn'));
  const doc = () => a.$('.artifact-frame').getAttribute('srcdoc');
  check('many files: the preview brings its script and style along', /data:text\/css/.test(doc()) && /defer src="data:text\/javascript[^"]*one/.test(doc()), doc());
  await a.click('.artifact-sheet button[aria-label="Close"]');
  await a.close();
  const wide = await open();
  check('many files: still there after a reload', /index\.html/.test(JSON.stringify(await wide.events())));
  await wide.close();
});
add('live preview', async ({ open, mock }) => {
  const a = await open();
  const plan = [['index.html', '<script src="app.js"></script>'], ['app.js', 'let v = 1']];
  const write = (p) => ({ delay: 1, frames: toolCallFrames('w' + Math.random(), 'write_file', { path: p[0], content: p[1] }) });
  mock.script = (b) => { const n = turnTools(b).length; return n < plan.length ? write(plan[n]) : say('ok'); };
  await a.click('.mode-chip');
  await a.click(a.byText('.menu-item', /^Auto/));
  await a.send('make it');
  await a.idle();
  await a.click('.files-chip');
  await a.click(a.$$('.files-sheet .file-row').find((r) => /index\.html/.test(r.textContent)).querySelector('.mini-btn'));
  const doc = () => a.$('.artifact-frame').getAttribute('srcdoc');
  const before = doc();
  plan.splice(0, 2, ['app.js', 'let v = 2']);
  await a.send('change it');
  await a.until(() => /v%20=%202/.test(doc()), 'the preview to follow', 5000).catch(() => {});
  check('live preview: it follows what the agent changes', /v%20=%201/.test(before) && /v%20=%202/.test(doc()), doc());
  await a.close();
}, { width: 1400, height: 900 });
add('mention', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => (b.messages.at(-1).role === 'tool' ? say('ok') : { delay: 1, frames: [...toolCallFrames('w1', 'write_file', { path: 'src/index.html', content: '<p>x</p>' })] });
  await a.click('.mode-chip');
  await a.click(a.byText('.menu-item', /^Auto/));
  await a.send('make it');
  await a.idle();
  await a.fill('.composer-input', 'look at @ind');
  check('mention: @ offers the workspace files', /src\/index\.html/.test(a.$('.slash').textContent));
  await a.key('Enter', {}, a.$('.composer-input'));
  check('mention: Enter puts the path in', a.$('.composer-input').value === 'look at src/index.html ' && !a.$('.slash'), a.$('.composer-input').value);
  await a.close();
});
add('cut short', async ({ open, mock }) => {
  const a = await open();
  let n = 0;
  mock.script = () => {
    n++;
    if (n === 1) return { ...say('One, two'), quiet: true };
    if (n === 2) return { delay: 1, frames: [...words(', three, four').map((w) => chunk({ content: w })), chunk({}, 'length')] };
    return say(', five.');
  };
  await a.send('count');
  await a.until(() => n === 3, 'both pick-ups');
  await a.idle();
  check('cut short: a stream that ends early or hits the length limit is carried on', /One, two, three, four, five\./.test(a.$('.msg-assistant .md').textContent), a.$('.msg-assistant').textContent);
  n = 0;
  await a.newChat();
  mock.script = () => ({ delay: 1, frames: [chunk({ reasoning: 'hmm' }), chunk({}, 'length')] });
  await a.send('think');
  await a.idle();
  check('cut short: only thinking, no answer: it says so', /length limit/.test(a.$('.turn-status').textContent) && !!a.$('.retry-btn'), a.$('.msg-assistant').textContent);
  await a.close();
});
add('two windows', async ({ open, mock, profile }) => {
  profile.windows = true;
  const a = await open();
  const b = await open();
  mock.script = () => say('Hello from window one.');
  await a.send('from one');
  await a.idle();
  await b.until(() => b.$$('.msg-user').length === 1 || b.$$('.session-row').length, 'the other window', 3000).catch(() => {});
  await b.click('.topbar button[aria-label="Sessions"]');
  const row = b.$$('.session-open').find((r) => /from one/.test(r.textContent));
  check('windows: a chat written in one shows up in the other', !!row, b.$('.drawer').textContent);
  await b.click(row);
  check('windows: with its reply', /Hello from window one/.test(b.$('.thread').textContent));
  await b.send('and from two');
  await b.idle();
  await sleep(120);
  check('windows: and back', a.$$('.msg-user').length === 2, a.$('.thread').textContent);
  await a.send('third');
  await a.idle();
  await sleep(120);
  const saved = (await a.events()).filter((s) => s.events.some((e) => e.text === 'from one'));
  check('windows: nothing is lost on either side', saved.length === 1 && saved[0].events.filter((e) => e.kind === 'user/message').map((e) => e.text).join() === 'from one,and from two,third', JSON.stringify(saved.map((s) => s.events.map((e) => e.kind))));
  await b.click('.topbar button[aria-label="Sessions"]');
  const del = b.$$('.session-row').find((r) => /from one/.test(r.textContent)).querySelector('.danger');
  await b.click(del);
  await b.click(del);
  await sleep(150);
  check('windows: deleted in one, gone in the other', !/from one/.test(a.$('.thread').textContent));
  await a.close();
  await b.close();
}, {});

add('limit', async ({ open, mock }) => {
  const a = await open();
  await a.click('.model-chip');
  await a.click(a.byText('.seg-btn', '$0.25'));
  await a.click('.sheet button[aria-label="Close"]');
  mock.script = () => usage(call('list_files', {}), { prompt_tokens: 10, completion_tokens: 5, cost: 0.1 });
  await a.send('loop');
  await a.idle();
  check('limit: a reply stops at the spending limit and offers to go on', mock.requests.length === 3 && /\$0\.25 limit \(\$0\.30 so far\)/.test(a.$('.turn-status').textContent) && !!a.$('.continue-btn'), a.$('.turn-status').textContent);
  await a.close();
});
add('other chat', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => say('Long answer to ' + lastUser(b) + ' ' + 'word '.repeat(60), 12);
  await a.send('alpha');
  await a.until('.live.has-text');
  await a.fill('.composer-input', 'beta');
  await a.click('.queue-btn');
  await a.newChat();
  await a.until(() => mock.requests.length === 2, 'queued message');
  await a.until(() => !a.$('.topbar .is-live'), 'both turns');
  await sleep(60);
  const all = await a.events();
  check('queue: a message waiting in another chat is answered there', all.some((s) => s.events.filter((e) => e.kind === 'user/message').map((e) => e.text).join() === 'alpha,beta' && s.events.at(-1).kind === 'turn/end'), JSON.stringify(all.map((s) => s.events.map((e) => e.kind + ':' + (e.text || '').slice(0, 10)))));
  check('queue: and the open chat stays empty', a.$$('.msg').length === 0);
  await a.close();
});
add('undo elsewhere', async ({ open, mock }) => {
  const a = await open();
  const write = (b) => (b.messages.at(-1).role === 'tool' ? say('ok') : call('write_file', { path: 'keep.txt', content: lastUser(b) }));
  mock.script = write;
  await a.send('first');
  await a.idle();
  await a.newChat();
  await a.send('second');
  await a.idle();
  await a.click('.files-chip');
  await a.click(a.$('.files-sheet .danger'));
  check('undo: deleting a file offers it back', !!a.$('.toast.has-undo'));
  await a.click('.files-sheet button[aria-label="Close"]');
  await a.newChat();
  await a.click('.toast.has-undo button');
  await sleep(60);
  const all = await a.events();
  const undone = all.filter((s) => s.events.some((e) => e.kind === 'edit/undo'));
  check('undo: it goes to the chat the file was in', undone.length === 1 && undone[0].events.some((e) => e.text === 'second'), JSON.stringify(all.map((s) => s.events.map((e) => e.kind))));
  await a.close();
}, { seed: { 'harness.mode': 'auto' } });
add('unanswered', async ({ open, mock }) => {
  const a = await open();
  mock.script = () => say('Here you go.');
  check('unanswered: a message without a reply offers one', !!a.$('.answer-btn'));
  await a.click('.answer-btn');
  await a.idle();
  check('unanswered: and gets it, sent once', a.$$('.msg-user').length === 1 && /Here you go/.test(a.$('.msg-assistant').textContent));
  await a.close();
}, { seed: { 'harness.sessions': JSON.stringify([{ id: 'u', title: 'U', updated_at: 1, messages: [], events: [{ seq: 1, at: 1, kind: 'user/message', id: 'm', text: 'anyone there?' }] }]) } });

// ------------------------------------------------------------ long chats
add('compact', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => (/summar/i.test(lastUser(b)) ? say('## Goal\n\nThe user likes pears.') : say('Noted: ' + lastUser(b).slice(0, 20)));
  for (const t of ['I like pears', 'I live in a blue house', 'My cat is called Ada']) {
    await a.send(t);
    await a.until(() => a.$$('.turn-meta').length === a.$$('.msg-user').length && !a.$('button[aria-label="Stop"]'), 'reply');
  }
  await a.cmd('/compact');
  await a.until('.summary-card');
  check('compact: /compact sums up the older part', /likes pears/.test(a.$('.summary-card').textContent) && a.$$('.msg-user').length === 3);
  await a.send('What do I like?');
  await a.until(() => a.$$('.turn-meta').length === 4, 'reply');
  const b = a.last();
  check('compact: the summary stands in for the old turns', JSON.stringify(b.messages).includes('likes pears') && !b.messages.some((m) => m.content === 'I like pears') && b.messages.some((m) => m.content === 'My cat is called Ada'));
  await a.click('button[aria-label="Context"]');
  check('compact: the context sheet says so', /older turns summed up/.test(a.$('.ctx-summary').textContent));
  await a.click('.sheet button[aria-label="Close"]');
  const old = JSON.parse(a.ls('harness.sessions'))[0];
  check('compact: the rollback mirror keeps every message', old.messages.filter((m) => m.type === 'user').length === 4);
  await a.close();
});
add('auto compact', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => (/summar/i.test(lastUser(b)) ? say('SUMMARY of it all') : say('ok '.repeat(20)));
  for (let i = 0; i < 4; i++) {
    await a.send('message ' + i + ' ' + 'lorem ipsum dolor '.repeat(700));
    await a.until(() => a.$$('.turn-meta').length === a.$$('.msg-user').length && !a.$('button[aria-label="Stop"]'), 'reply ' + i);
  }
  await a.until('.summary-card', 'summary', 4000).catch(() => null);
  check('auto: a chat that outgrows its budget is summed up first', !!a.$('.summary-card') && mock.requests.some((r) => JSON.stringify(r.body.messages).includes('SUMMARY of it all')), a.$$('.msg-user').length + ' messages, ' + mock.requests.length + ' requests');
  await a.close();
}, { seed: { 'harness.prefs': JSON.stringify({ budget: 12000 }) } });

// -------------------------------------------- search, palette, slash menu
add('find', async ({ open, mock }) => {
  const a = await open();
  mock.script = (b) => say('Reply to ' + lastUser(b));
  await a.send('The heron stands in the reeds');
  await a.idle();
  await a.newChat();
  await a.send('Bread needs salt');
  await a.idle();
  await a.fill('.composer-input', '/');
  check('slash: lists the commands', a.$$('.slash .menu-item').length === 16);
  await a.fill('.composer-input', '/se');
  await a.key('ArrowDown', {}, a.$('.composer-input'));
  await a.key('ArrowUp', {}, a.$('.composer-input'));
  await a.key('Enter', {}, a.$('.composer-input'));
  check('slash: Enter runs the marked one', !!a.$('.palette') && a.$('.composer-input').value === '');
  await a.fill('.palette input', 'heron');
  check('search: finds a message in another chat', /heron/.test(a.$('.palette mark')?.textContent || ''));
  await a.click(a.$('.palette mark').closest('button'));
  await sleep(120);
  check('search: opens it at the message', /heron/.test(a.$('.msg-user').textContent) && !!a.$('.is-found') && !a.$('.palette'));
  await a.key('k', { metaKey: true }, a.document.body);
  check('keyboard: Cmd+K opens commands', !!a.$('.palette'));
  await a.key('Escape', {}, a.$('.palette input'));
  check('keyboard: Esc closes it', !a.$('.palette'));
  await a.key('?', {}, a.document.body);
  check('keyboard: ? lists the shortcuts', /New chat/.test(a.$('.help-sheet').textContent));
  await a.key('Escape', {}, a.document.body);
  await a.click('button[aria-label="Sessions"]');
  check('list: grouped by day, newest first', /Today/.test(a.$('.list-head').textContent) && /Bread/.test(a.$('.session-title').textContent));
  await a.fill('.chat-search', 'reeds');
  check('list: search narrows it to hits', a.$$('.hit').length >= 1 && a.$('.drawer-list[hidden]') !== null);
  await a.fill('.chat-search', '');
  await a.click(a.$$('button[aria-label="Pin session"]')[1]);
  check('list: a pinned chat comes first', /Pinned/.test(a.$('.list-head').textContent) && /heron/.test(a.$('.session-title').textContent));
  await a.click(a.$$('button[aria-label="Delete session"]')[0]);
  await a.click(a.$$('button[aria-label="Delete session"]')[0]);
  await a.until('.toast.has-undo');
  check('list: delete can be undone', a.$$('.session-row').length === 1);
  await a.click('.toast button');
  check('list: and the chat is back, pin and all', a.$$('.session-row').length === 2 && /Pinned/.test(a.$('.list-head').textContent));
  await a.click('.drawer button[aria-label="Close"]');
  await a.cmd('/export');
  const md = await a.downloads.at(-1).blob.text();
  check('export: one chat as Markdown', /\.md$/.test(a.downloads.at(-1).name) && /heron/.test(md) && !md.includes('demo-token'));
  await a.fill('.composer-input', 'half a thou');
  await a.newChat();
  check('drafts: a new chat starts empty', a.$('.composer-input').value === '');
  await a.click('button[aria-label="Sessions"]');
  await a.click(a.$$('.session-open').find((e) => /heron/.test(e.textContent)));
  check('drafts: unsent text comes back with its chat', a.$('.composer-input').value === 'half a thou');
  check('find: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});

// ------------------------------------------------------------- settings
add('look', async ({ open, mock }) => {
  let a = await open();
  check('look: someone who already uses Harness keeps the dark look', a.document.documentElement.dataset.theme === 'dark');
  await a.click('.model-chip');
  await a.click(a.byText('.seg-btn', 'Light'));
  check('look: Light applies at once', a.document.documentElement.dataset.theme === 'light' && a.$('meta[name=theme-color]').content === '#faf9f5');
  await a.click(a.byText('.seg-btn', 'Large'));
  check('look: text size', a.document.documentElement.style.getPropertyValue('--text-scale') === '1.12');
  await a.click('button[aria-label="Enter sends"]');
  await a.fill('.instructions', 'Be brief.');
  await a.click(a.byText('.seg-btn', '64k'));
  await a.click(a.byText('.sheet button', 'Load list'));
  await a.until(() => a.$$('.model-row').length === 3, 'model rows');
  check('models: price, context and what they can do', /\$3 in, \$15 out per 1M · 256k context/.test(a.$('.model-row').textContent) && /free/.test(a.$$('.model-row')[2].textContent), a.$('.model-row').textContent);
  await a.fill('input[aria-label="Filter models"]', 'claude');
  check('models: filter', a.$$('.model-row').length === 1);
  await a.click('.model-row');
  check('models: a tap fills the box, Save locks it', a.$('input[aria-label="Model"]').value === 'anthropic/claude-sonnet-4.5' && a.$('.model-name').textContent === 'grok-4.7');
  await a.click('.sheet-foot .primary-btn');
  await a.close();
  a = await open();
  check('look: kept after a reload', a.document.documentElement.dataset.theme === 'light' && a.$('.model-name').textContent === 'claude-sonnet-4.5');
  await a.fill('.composer-input', 'hey');
  await a.key('Enter', {}, a.$('.composer-input'));
  await a.until(() => mock.requests.length === 1, 'request');
  check('settings: Enter sends, instructions ride along', /Be brief\./.test(a.last().messages[0].content));
  check('look: no script errors', a.errors.length === 0, a.errors.join(' | '));
  await a.close();
});
add('first run', async ({ mock }) => {
  for (const mode of ['streamed', 'broken']) {
    let used = 0;
    const p = makeProfile();
    p.dark = false;
    const a = await boot(HTML, p, { url: 'http://127.0.0.1:' + mock.server.address().port + '/', beforeParse(w) {
      const W = {};
      for (const k of ['Module', 'Instance', 'Memory', 'Table', 'compile', 'instantiate', 'RuntimeError']) W[k] = WebAssembly[k];
      W.compileStreaming = async (r) => { used++; if (mode === 'broken') throw new Error('no'); return WebAssembly.compileStreaming(r); };
      w.WebAssembly = W;
    } });
    check(`start: ${mode === 'broken' ? 'falls back when the fast way fails' : 'unpacks and compiles in one go'}`, used === 1 && a.$$('.suggest').length === 4);
    check(`look: a new profile follows a light device (${mode})`, a.document.documentElement.dataset.theme === 'light');
    await a.close();
  }
});

// -------------------------------------------------------------- desktop
add('desktop', async ({ open, mock }) => {
  const a = await open();
  check('desktop: chat list beside the chat', !!a.$('.drawer.is-side') && !a.$('.overlay'));
  await a.key('b', { metaKey: true }, a.document.body);
  check('desktop: Cmd+B hides it, and that is remembered', !a.$('.drawer.is-side') && JSON.parse(a.ls('harness.prefs')).sidebar === false);
  await a.click('button[aria-label="Sessions"]');
  check('desktop: the button brings it back', !!a.$('.drawer.is-side'));
  mock.script = (b) => say('```html\n<h1>Hi</h1>\n```');
  await a.send('page');
  await a.idle();
  await a.click(a.byText('.codecard button', 'Preview'));
  check('desktop: a preview opens beside the chat, still sandboxed', !!a.$('.dock iframe') && !a.$('.overlay') && a.$('.dock iframe').getAttribute('sandbox') === 'allow-scripts');
  await a.key('Escape', {}, a.document.body);
  check('desktop: Esc closes it', !a.$('.dock'));
  await a.close();
}, { width: 1440, height: 900 });

// -------------------------------------------------- pictures, long thread
add('pictures', async ({ open, mock }) => {
  const a = await open();
  a.window.harnessKit.shrinkImage = () => Promise.resolve('data:image/jpeg;base64,/9j/4AAQ');
  await a.setFile('.attach-input', [new File([new Uint8Array(4)], 'p.png', { type: 'image/png' })]);
  await a.until('.thumb');
  await a.send('What is this?');
  await a.until(() => mock.requests.length === 1, 'request');
  const c = a.last().messages.at(-1).content;
  check('pictures: sent in the OpenRouter shape', Array.isArray(c) && c[0].text === 'What is this?' && c[1].image_url.url.startsWith('data:image/jpeg'));
  check('pictures: shown in the chat, box cleared', !!a.$('.msg-user .pictures img') && !a.$('.thumb'));
  await a.close();
});
add('window', async ({ open }) => {
  const a = await open();
  check('long chat: only the newest part is in the page', a.$$('.msg-user').length === 20 && /Show earlier messages \(\d+\)/.test(a.$('.earlier-btn').textContent), a.$$('.msg-user').length + '');
  await a.click('.earlier-btn');
  check('long chat: earlier messages on request', a.$$('.msg-user').length === 40);
  await a.close();
}, { seed: { 'harness.sessions': JSON.stringify([{ id: 'long', title: 'Long', updated_at: 1, messages: Array.from({ length: 200 }, (_, i) => (i % 2 ? { id: 'm' + i, type: 'assistant', content: 'answer ' + i, model: 'x', status: 'Done' } : { id: 'm' + i, type: 'user', content: 'question ' + i })) }]) } });

// ------------------------------------------------------ thinking, steps
add('thinking', async ({ open, mock }) => {
  const a = await open();
  let n = 0;
  mock.script = () => (++n % 9 ? { delay: 2, frames: [chunk({ reasoning: 'Let me see. ' }), ...toolCallFrames('c' + n, 'list_files', {})] } : say('never'));
  await a.send('loop');
  await a.idle();
  check('thinking: folded above the step', /Let me see/.test(a.$('.think').textContent) && !a.$('.think').open);
  check('steps: stops at the limit and offers to go on', /step limit/.test(a.$('.turn-status').textContent) && !!a.$('.continue-btn') && mock.requests.length === 8);
  check('thinking: not sent back to the model', !JSON.stringify(a.last().messages).includes('Let me see'));
  await a.close();
});
add('sandbox', async ({ open, mock }) => {
  const a = await open();
  const ran = [];
  a.window.harnessKit.runJs = (code, files) => { ran.push([code, files]); return Promise.resolve(JSON.stringify({ ok: true, value: '42', logs: ['hello'], errors: [] })); };
  a.window.harnessKit.checkPage = () => Promise.resolve(JSON.stringify({ ok: false, value: '', logs: [], errors: ['x is not defined (line 3)'], title: 'T', text: 'Hi' }));
  mock.script = (b) => {
    const n = turnTools(b).length;
    if (n === 0) return call('run_js', { code: 'return 6 * 7' });
    if (n === 1) return call('write_file', { path: 'i.html', content: '<script>x</script>' });
    if (n === 2) return call('check_page', { path: 'i.html' });
    return say('Checked.');
  };
  await a.send('compute');
  await a.until('.approve');
  check('run_js: asks first and shows the code', /return 6 \* 7/.test(a.$('.approve pre').textContent) && /sandbox/.test(a.$('.approve-q').textContent) && ran.length === 0);
  await a.click('.approve-btn.turn');
  await a.idle();
  check('run_js: result and console go to the model', ran[0][0] === 'return 6 * 7' && /42/.test(turnTools(mock.requests[1].body)[0].content) && /hello/.test(turnTools(mock.requests[1].body)[0].content));
  check('check_page: errors go to the model', /x is not defined/.test(a.last().messages.at(-1).content) && a.$$('.act').at(-1).dataset.status === 'err');
  await a.close();
});

await Promise.all(groups.map((g) => g()));
process.exit(done() ? 1 : 0);
