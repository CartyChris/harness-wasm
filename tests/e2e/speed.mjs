// How fast is one build against another, in a real Chrome? Nothing here fails:
// it measures and prints a table.
//
//   node tests/e2e/speed.mjs <old.html> <new.html>
import { startMock } from './mock-proxy.mjs';
import { createRequire } from 'node:module';
import { statSync } from 'node:fs';

const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PW_CORE || 'playwright-core');
const files = process.argv.slice(2);
if (!files.length) throw new Error('usage: speed.mjs <build.html> [more builds]');
const ROUNDS = 5;
const median = (a) => [...a].sort((x, y) => x - y)[Math.floor(a.length / 2)];

// Sixty chats, the open one with 120 exchanges of Markdown and code.
const answer = 'Here is **step** one with `code` and a list:\n\n- first\n- second\n\n```js\n' + 'const a = 1;\n'.repeat(12) + '```\n\nDone.';
const log = (n) => Array.from({ length: n }, (_, i) => [
  { kind: 'user/message', id: 'u' + i, text: 'Question ' + i },
  { kind: 'turn/start', turn: 't' + i, model: 'x-ai/grok-4.7', mode: 'ask' },
  { kind: 'assistant/message', turn: 't' + i, step: 1, text: answer, partial: false },
  { kind: 'turn/end', turn: 't' + i, outcome: { status: 'done' } },
]).flat().map((e, i) => ({ seq: i + 1, at: 1000 + i, ...e }));
const heavy = JSON.stringify(Array.from({ length: 60 }, (_, i) => ({ id: 's' + i, title: 'Chat ' + i, updated_at: 1e12 - i, messages: [], events: log(i === 0 ? 120 : 6) })));

const browser = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', headless: true });
const rows = [];
let port = 8821;
for (const file of files) {
  const mock = await startMock(port, file);
  const origin = 'http://127.0.0.1:' + port++;
  const fresh = async (sessions) => {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    await ctx.addInitScript(([base, seed]) => {
      if (window.top !== window || localStorage.getItem('harness.settings')) return;
      localStorage.setItem('harness.settings', JSON.stringify({ base_url: base, token: 'demo-token' }));
      if (seed) localStorage.setItem('harness.sessions', seed);
    }, [origin, sessions || '']);
    const page = await ctx.newPage();
    const cdp = await ctx.newCDPSession(page);
    await cdp.send('Performance.enable');
    const busy = async () => (await cdp.send('Performance.getMetrics')).metrics.find((m) => m.name === 'TaskDuration').value * 1000;
    const load = async () => {
      await page.goto(origin + '/');
      await page.waitForSelector('.composer-input');
      return page.evaluate(() => performance.now());
    };
    return { ctx, page, busy, load };
  };
  const starts = [];
  const heavyStarts = [];
  const streams = [];
  const shown = []; // characters on screen at the end: proof that it waited for all of it
  const a = await fresh();
  for (let i = 0; i < ROUNDS; i++) starts.push(await a.load());
  for (let i = 0; i < 3; i++) {
    await a.page.click('button[aria-label="New chat"]');
    await a.page.fill('.composer-input', 'a long essay 3000 please');
    const t0 = await a.busy();
    await a.page.click('button[aria-label="Send"]');
    await a.page.waitForFunction(() => !document.querySelector('button[aria-label="Stop"]') && document.querySelector('.turn-foot'), null, { timeout: 60000 });
    streams.push((await a.busy()) - t0);
    shown.push(await a.page.evaluate(() => document.querySelector('.msg-assistant').textContent.length));
  }
  await a.ctx.close();
  const b = await fresh(heavy);
  await b.load(); // moves the old chats into IndexedDB
  await b.page.waitForTimeout(300);
  for (let i = 0; i < ROUNDS; i++) heavyStarts.push(await b.load());
  await b.ctx.close();
  mock.server.close();
  rows.push({ kb: Math.round(statSync(file).size / 1000), start_ms: Math.round(median(starts)), start_60_chats_ms: Math.round(median(heavyStarts)), stream_3000_tokens_work_ms: Math.round(median(streams)), chars_shown: Math.min(...shown) });
}
await browser.close();
files.forEach((f, i) => console.log('SPEED ' + f + ' ' + JSON.stringify(rows[i])));
if (process.env.GITHUB_ACTIONS && rows.length === 2) {
  console.log('::notice title=speed in Chrome, before and after::' + Object.keys(rows[0]).map((k) => `${k}: ${rows[0][k]} → ${rows[1][k]}`).join(' · '));
}
process.exit(0);
