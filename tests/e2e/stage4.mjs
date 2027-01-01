// What only a real browser can show of Stage 4: the sandbox really runs code
// and really has no network, the desktop layout, light and dark, focus, and
// how fast a long reply streams.
//
//   PW_CORE=<path to playwright-core> SHOTS=<dir> node tests/e2e/stage4.mjs
import { startMock, chunk, words, toolCallFrames } from './mock-proxy.mjs';
import { createRequire } from 'node:module';
import { mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const ROOT = dirname(dirname(dirname(fileURLToPath(import.meta.url))));
const HTML = process.argv[2] || join(ROOT, 'dist', 'harness.html');
const SHOTS = process.env.SHOTS || join(ROOT, 'target', 'shots');
mkdirSync(SHOTS, { recursive: true });
const PORT = Number(process.env.E2E_PORT || 8801);
const { chromium } = require(process.env.PW_CORE || 'playwright-core');

let failures = 0;
function check(name, ok, detail) {
  console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' — ' + detail : ''));
  if (!ok && process.env.GITHUB_ACTIONS) console.log('::error title=stage4::' + name + ' — ' + String(detail || '').replace(/\n/g, ' ').slice(0, 800));
  if (!ok) failures++;
}

const mock = await startMock(PORT, HTML);
const ORIGIN = 'http://127.0.0.1:' + PORT;
const say = (t, delay = 2) => ({ delay, frames: words(t).map((w) => chunk({ content: w })) });
const call = (name, args) => ({ delay: 2, frames: toolCallFrames('c' + Math.random().toString(36).slice(2), name, args) });
const results = (b) => b.messages.slice(b.messages.map((m) => m.role).lastIndexOf('user') + 1).filter((m) => m.role === 'tool').map((m) => m.content);
const browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', headless: true });

async function open(opts) {
  const ctx = await browser.newContext(opts);
  await ctx.addInitScript((origin) => {
    if (window.top !== window) return;
    if (!localStorage.getItem('harness.settings')) localStorage.setItem('harness.settings', JSON.stringify({ base_url: origin, token: 'demo-token' }));
    if (!localStorage.getItem('harness.mode')) localStorage.setItem('harness.mode', 'auto');
  }, ORIGIN);
  const page = await ctx.newPage();
  page.errors = [];
  page.on('pageerror', (e) => page.errors.push(e.message));
  await page.goto(ORIGIN + '/');
  await page.waitForSelector('.composer-input');
  page.send = async (t) => { await page.fill('.composer-input', t); await page.click('button[aria-label="Send"]'); };
  page.idle = () => page.waitForFunction(() => !document.querySelector('button[aria-label="Stop"]') && document.querySelector('.turn-foot'), null, { timeout: 30000 });
  page.overflow = () => page.evaluate(() => [document.documentElement, document.querySelector('.app'), document.querySelector('.thread'), document.querySelector('.composer-row'), document.querySelector('.sheet-body')]
    .filter((e) => e && e.scrollWidth > e.clientWidth + 1).map((e) => e.className + ' ' + e.scrollWidth + '>' + e.clientWidth).join(', '));
  return { ctx, page };
}
async function step(name, fn) {
  try { await fn(); } catch (e) { check(name + ': ran to the end', false, String(e && e.message)); }
}

// ------------------------------------------------------------- sandbox
await step('sandbox', async () => {
  const { ctx, page } = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  const outside = [];
  page.on('request', (r) => { if (/leak/.test(r.url())) outside.push(r.url()); });
  const code = [
    'console.log("files", Object.keys(files).join());',
    'let net = "open"; try { await fetch("' + ORIGIN + '/leak"); } catch (e) { net = "blocked"; }',
    'let store = "open"; try { localStorage.length; } catch (e) { store = "blocked"; }',
    'return { net, store, sum: [1, 2, 3].reduce((a, b) => a + b) };',
  ].join('\n');
  const html = '<!DOCTYPE html><title>Probe</title><body><h1>Hi there</h1><script>document.body.append(" ready"); fetch("' + ORIGIN + '/leak2").catch(() => console.log("no network")); setTimeout(() => undefinedThing(), 20);</script></body>';
  mock.script = (b) => {
    const r = results(b);
    if (r.length === 0) return call('write_file', { path: 'p.html', content: html });
    if (r.length === 1) return call('run_js', { code });
    if (r.length === 2) return call('run_js', { code: 'while (true) {}' });
    if (r.length === 3) return call('check_page', { path: 'p.html', script: 'return document.querySelector("h1").textContent' });
    return say('Done.');
  };
  await page.send('probe the sandbox');
  await page.idle();
  const r = results(mock.requests.at(-1).body);
  check('sandbox: code runs and returns', /"sum":6/.test(r[1]) && /files p\.html/.test(r[1]), r[1]);
  check('sandbox: no network, no storage', /"net":"blocked"/.test(r[1]) && /"store":"blocked"/.test(r[1]) && outside.length === 0, r[1] + ' ' + outside.join());
  check('sandbox: an endless loop is stopped and the app lives on', /stopped after 5 s/.test(r[2]), r[2]);
  check('sandbox: a page reports its errors, title, text and script result', /undefinedThing is not defined/.test(r[3]) && /title: Probe/.test(r[3]) && /Hi there/.test(r[3]) && /script returned: Hi there/.test(r[3]), r[3]);
  check('sandbox: no frame is left behind', (await page.locator('body > iframe').count()) === 0);
  await page.click('.diff-foot .mini-btn >> text=Preview');
  await page.click('.artifact-sheet .secondary-btn >> text=Check');
  await page.waitForSelector('.check.is-err');
  check('preview: Check lists the errors and offers a fix', /undefinedThing/.test(await page.textContent('.check')) && (await page.locator('.check button').count()) === 1);
  await page.screenshot({ path: join(SHOTS, '40-check-phone.png') });
  // The broken page the agent checks reports its own error from its frame.
  const own = page.errors.filter((e) => !/undefinedThing/.test(e));
  check('sandbox: no page errors', own.length === 0, own.join(' | '));
  await ctx.close();
});

// ------------------------------------------- phone: width, focus, looks
for (const scheme of ['light', 'dark']) {
  await step('phone ' + scheme, async () => {
    const { ctx, page } = await open({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, colorScheme: scheme });
    await page.evaluate((s) => localStorage.setItem('harness.prefs', JSON.stringify({ theme: s })), scheme);
    await page.reload();
    await page.waitForSelector('.composer-input');
    mock.script = (b) => {
      const r = results(b);
      if (/plan/.test(JSON.stringify(b.messages.at(-1))) && r.length === 0) return call('update_plan', { items: [{ text: 'A first step with a rather long name to see how it is cut', status: 'doing' }, { text: 'Second', status: 'todo' }] });
      if (r.length === 1) return call('write_file', { path: 'a-very-long-folder-name/and-a-very-long-file-name.html', content: '<h1>x</h1>\n' });
      if (r.length === 2) return call('ask_user', { question: 'Which one?', options: ['The first', 'The second'] });
      return say('All **done**.\n\n```js\nconst aLongLine = "' + 'x'.repeat(120) + '";\n```');
    };
    await page.send('plan it');
    await page.waitForSelector('.question');
    check(`phone ${scheme}: nothing wider than the screen (question, plan)`, (await page.overflow()) === '', await page.overflow());
    await page.screenshot({ path: join(SHOTS, `41-question-${scheme}.png`) });
    await page.fill('.composer-input', 'one more thing');
    await page.waitForSelector('.queue-btn');
    check(`phone ${scheme}: the row fits with a second send button`, (await page.overflow()) === '', await page.overflow());
    await page.fill('.composer-input', '');
    await page.click('.answers button >> nth=0');
    await page.idle();
    check(`phone ${scheme}: nothing wider than the screen (done)`, (await page.overflow()) === '', await page.overflow());
    await page.screenshot({ path: join(SHOTS, `42-done-${scheme}.png`) });
    for (const [label, name] of [['Sessions', 'drawer'], ['Model and connection settings', 'settings'], ['Workspace files', 'files'], ['Context', 'context']]) {
      await page.click(`button[aria-label="${label}"]`);
      await page.waitForSelector('.overlay');
      await page.waitForTimeout(280);
      check(`phone ${scheme}: ${name} fits and takes the focus`, (await page.overflow()) === '' && (await page.evaluate(() => !!document.activeElement.closest('.overlay'))), await page.overflow());
      const small = await page.evaluate(() => [...document.querySelectorAll('.overlay button:not(.overlay-backdrop), .overlay label.secondary-btn')].map((b) => [b, b.getBoundingClientRect()]).filter(([, r]) => r.width && (r.height < 43.5 || r.width < 43.5)).map(([b, r]) => (b.className || b.textContent) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height)).join(', '));
      check(`phone ${scheme}: ${name} tap targets are 44px`, small === '', small);
      await page.screenshot({ path: join(SHOTS, `43-${name}-${scheme}.png`) });
      await page.keyboard.press('Escape');
      await page.waitForSelector('.overlay', { state: 'detached' });
      check(`phone ${scheme}: Esc gives the focus back after ${name}`, (await page.evaluate(() => document.activeElement.getAttribute('aria-label'))) === label, await page.evaluate(() => document.activeElement.outerHTML.slice(0, 120)));
    }
    check(`phone ${scheme}: no page errors`, page.errors.length === 0, page.errors.join(' | '));
    await ctx.close();
  });
}

// ----------------------------------------- a page made of several files
await step('many files', async () => {
  const { ctx, page } = await open({ viewport: { width: 1440, height: 900 } });
  const files = [
    ['index.html', '<!doctype html><link rel="stylesheet" href="css/s.css"><h1>plain</h1><script defer src="js/app.js"></script><script type="module" src="js/mod.js"></script>'],
    ['css/s.css', 'h1 { color: rgb(1, 2, 3) }'],
    ['js/app.js', 'document.querySelector("h1").textContent = "classic";'],
    ['js/word.js', 'export const word = " and module";'],
    ['js/mod.js', 'import { word } from "./word.js";\nconst h = document.querySelector("h1"); h.textContent += word + " " + getComputedStyle(h).color;'],
  ];
  mock.script = (b) => { const n = results(b).length; return n < files.length ? call('write_file', { path: files[n][0], content: files[n][1] }) : n === files.length ? call('check_page', { path: 'index.html' }) : say('Built.'); };
  await page.send('make a page of several files');
  await page.idle();
  const said = results(mock.requests.at(-1).body).at(-1);
  check('many files: scripts, modules and styles all work in the sandbox', /classic and module rgb\(1, 2, 3\)/.test(said), said);
  await ctx.close();
});

// -------------------------------------- the button row on narrow phones
await step('narrow', async () => {
  const { ctx, page } = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  mock.script = (b) => (results(b).length ? { delay: 60, frames: words('word '.repeat(150)).map((w) => chunk({ content: w })) } : call('write_file', { path: 'a.txt', content: 'x' }));
  for (const mode of ['Auto', 'Ask', 'Read-only']) {
    await page.click('.mode-chip');
    await page.click(`.menu-item >> text="${mode}"`);
    for (const width of [320, 360, 375, 390]) {
      await page.setViewportSize({ width, height: 700 });
      check(`narrow: ${mode} at ${width}`, (await page.overflow()) === '', await page.overflow());
    }
  }
  await page.click('.mode-chip');
  await page.click('.menu-item >> text="Auto"');
  await page.send('go');
  await page.waitForSelector('.live.has-text');
  await page.fill('.composer-input', 'and then');
  await page.waitForSelector('.queue-btn');
  for (const width of [320, 360, 375, 390]) {
    await page.setViewportSize({ width, height: 700 });
    check(`narrow: working, with text, at ${width}`, (await page.overflow()) === '', await page.overflow());
  }
  await ctx.close();
});

// ------------------------------------------------------------- desktop
for (const scheme of ['light', 'dark']) {
  await step('desktop ' + scheme, async () => {
    const { ctx, page } = await open({ viewport: { width: 1440, height: 900 }, colorScheme: scheme });
    await page.evaluate((s) => localStorage.setItem('harness.prefs', JSON.stringify({ theme: s })), scheme);
    await page.reload();
    await page.waitForSelector('.drawer.is-side');
    mock.script = (b) => (results(b).length ? say('Here is the page.') : call('write_file', { path: 'index.html', content: '<body style="font:20px sans-serif;background:#eef"><h1>Hello desktop</h1></body>' }));
    await page.send('make a page');
    await page.idle();
    await page.click('.diff-foot .mini-btn >> text=Preview');
    await page.waitForSelector('.dock iframe');
    await page.waitForTimeout(200);
    const box = await page.evaluate(() => ['.drawer', '.chat', '.dock'].map((s) => { const r = document.querySelector(s).getBoundingClientRect(); return [Math.round(r.left), Math.round(r.right), Math.round(r.height)]; }));
    check(`desktop ${scheme}: list, chat and preview side by side`, box[0][1] <= box[1][0] + 1 && box[1][1] <= box[2][0] + 1 && box[2][1] <= 1440 && box.every((b) => b[2] === 900) && (await page.overflow()) === '', JSON.stringify(box) + (await page.overflow()));
    await page.screenshot({ path: join(SHOTS, `44-desktop-${scheme}.png`) });
    await page.keyboard.press('Escape');
    await page.keyboard.press('Control+k');
    await page.waitForSelector('.palette');
    check(`desktop ${scheme}: the palette is ready to type in`, await page.evaluate(() => document.activeElement.matches('.palette input')));
    for (let i = 0; i < 40; i++) await page.keyboard.press('Tab');
    check(`desktop ${scheme}: Tab stays inside the dialog`, await page.evaluate(() => !!document.activeElement.closest('.palette')));
    await page.screenshot({ path: join(SHOTS, `45-palette-${scheme}.png`) });
    await page.keyboard.press('Escape');
    check(`desktop ${scheme}: no page errors`, page.errors.length === 0, page.errors.join(' | '));
    await ctx.close();
  });
}

// --------------------------------------------------------------- speed
await step('speed', async () => {
  const { ctx, page } = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  mock.script = null;
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('Performance.enable');
  const busy = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
  const t0 = await busy();
  await page.send('a long essay 3000 please');
  await page.idle();
  const t1 = await busy();
  console.log('SPEED ' + JSON.stringify({ stream3000_task_ms: Math.round((t1.TaskDuration - t0.TaskDuration) * 1000), script_ms: Math.round((t1.ScriptDuration - t0.ScriptDuration) * 1000), layout_ms: Math.round((t1.LayoutDuration - t0.LayoutDuration) * 1000) }));
  await page.waitForTimeout(150);
  check('speed: a long reply ends in view', await page.evaluate(() => { const t = document.getElementById('thread'); return t.scrollHeight - t.scrollTop - t.clientHeight < 120; }));
  const starts = [];
  for (let i = 0; i < 5; i++) {
    await page.goto(ORIGIN + '/?' + i);
    await page.waitForSelector('.composer-input');
    starts.push(await page.evaluate(() => performance.now()));
  }
  console.log('SPEED ' + JSON.stringify({ start_ms: starts.map(Math.round) }));
  await ctx.close();
});

await browser.close();
mock.server.close();
console.log(failures === 0 ? 'stage4: PASS' : 'stage4: ' + failures + ' FAILED');
process.exit(failures === 0 ? 0 : 1);
