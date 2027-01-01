// Boots a packed harness.html inside jsdom: the real WebAssembly, the real
// loader, a fake IndexedDB and the loopback mock proxy. No browser needed, so
// these checks run anywhere Node runs. Layout and pixels are NOT covered here
// (jsdom has no layout engine): tests/e2e/run.mjs does that in Chromium.
import 'fake-indexeddb/auto';
import { IDBFactory } from 'fake-indexeddb';
import { JSDOM, VirtualConsole } from 'jsdom';
import { readFileSync } from 'node:fs';
import { performance } from 'node:perf_hooks';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** One browser profile: localStorage + IndexedDB that outlive page loads. */
export function makeProfile(seed = {}) {
  return { local: new Map(Object.entries(seed)), idb: new IDBFactory(), dark: true, online: true, coarse: true };
}

const PASS_THROUGH = [
  'fetch', 'Request', 'Response', 'Headers', 'AbortController', 'AbortSignal', 'ReadableStream',
  'ReadableStreamDefaultReader', 'DecompressionStream', 'CompressionStream', 'TextDecoder', 'TextEncoder',
  'Blob', 'structuredClone',
];

export async function boot(htmlPath, profile, opts = {}) {
  const errors = [];
  const vc = new VirtualConsole();
  vc.on('jsdomError', (e) => {
    if (!/Not implemented/.test(String(e && e.message))) errors.push(String(e && (e.detail || e.message)));
  });
  vc.on('error', (...a) => errors.push(a.map(String).join(' ')));
  const html = readFileSync(htmlPath, 'utf8');
  const t0 = performance.now();
  const clipboard = { text: '' };
  const downloads = [];
  const media = [];
  const width = opts.width || 390;
  let gone = false;
  const channels = [];
  const dom = new JSDOM(html, {
    url: opts.url || 'http://127.0.0.1:8899/',
    runScripts: 'dangerously',
    pretendToBeVisual: true,
    virtualConsole: vc,
    beforeParse(w) {
      for (const [k, v] of profile.local) w.localStorage.setItem(k, v);
      w.indexedDB = profile.idb;
      for (const k of PASS_THROUGH) if (globalThis[k]) w[k] = globalThis[k];
      for (const k of Object.getOwnPropertyNames(globalThis)) if (/^IDB/.test(k)) w[k] = globalThis[k];
      w.visualViewport = Object.assign(new w.EventTarget(), { height: opts.height || 844, width, offsetTop: 0 });
      w.matchMedia = (q) => {
        const m = Object.assign(new w.EventTarget(), { media: q });
        Object.defineProperty(m, 'matches', {
          get() {
            if (/prefers-color-scheme:\s*dark/.test(q)) return profile.dark;
            if (/prefers-color-scheme:\s*light/.test(q)) return !profile.dark;
            if (/pointer:\s*coarse/.test(q)) return profile.coarse;
            const min = /min-width:\s*(\d+)px/.exec(q);
            return min ? width >= Number(min[1]) : false;
          },
        });
        media.push(m);
        return m;
      };
      w.scrollTo = () => {};
      w.Element.prototype.scrollIntoView = function () { w.__scrolled = this; };
      Object.defineProperty(w.navigator, 'clipboard', {
        value: { writeText: async (t) => { clipboard.text = String(t); }, readText: async () => clipboard.text },
      });
      Object.defineProperty(w.navigator, 'onLine', { get: () => profile.online });
      w.URL.createObjectURL = (b) => { downloads.push({ blob: b }); return 'blob:mock/' + downloads.length; };
      w.URL.revokeObjectURL = () => {};
      w.HTMLAnchorElement.prototype.click = function () {
        if (this.download && downloads.length) downloads[downloads.length - 1].name = this.download;
      };
      if (profile.windows) {
        w.BroadcastChannel = class extends BroadcastChannel {
          constructor(name) { super(name); this.unref(); channels.push(this); }
        };
      }
      const later = w.queueMicrotask;
      w.queueMicrotask = (f) => later(() => { if (!gone) f(); });
      if (opts.beforeParse) opts.beforeParse(w);
    },
  });
  const { window } = dom;
  const { document } = window;
  const $ = (s) => document.querySelector(s);
  const $$ = (s) => [...document.querySelectorAll(s)];
  const until = async (what, label, ms = 15000) => {
    const end = Date.now() + ms;
    for (;;) {
      const v = typeof what === 'string' ? $(what) : what();
      if (v) return v;
      if (Date.now() > end) {
        throw new Error('timeout waiting for ' + (label || what) + (errors.length ? ' · errors: ' + errors.slice(0, 3).join(' | ') : ''));
      }
      await sleep(8);
    }
  };
  const click = async (target) => {
    const el = typeof target === 'string' ? await until(target) : target;
    if (!el) throw new Error('click: no element');
    el.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    await sleep(0);
    return el;
  };
  const byText = (sel, text) =>
    $$(sel).find((e) => (text instanceof RegExp ? text.test(e.textContent) : e.textContent.trim() === text));
  const fill = async (target, value) => {
    const el = typeof target === 'string' ? await until(target) : target;
    const proto = { TEXTAREA: window.HTMLTextAreaElement, SELECT: window.HTMLSelectElement }[el.tagName] || window.HTMLInputElement;
    Object.getOwnPropertyDescriptor(proto.prototype, 'value').set.call(el, value);
    el.dispatchEvent(new window.Event('input', { bubbles: true }));
    el.dispatchEvent(new window.Event('change', { bubbles: true }));
    await sleep(0);
  };
  const key = async (k, init = {}, el = document.activeElement || document.body) => {
    el.dispatchEvent(new window.KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...init }));
    await sleep(0);
  };
  const setFile = async (sel, files) => {
    const el = await until(sel);
    Object.defineProperty(el, 'files', { configurable: true, value: { length: files.length, item: (i) => files[i], ...files } });
    el.dispatchEvent(new window.Event('change', { bubbles: true }));
    await sleep(0);
  };
  const close = async ({ hide = true } = {}) => {
    if (hide) window.dispatchEvent(new window.Event('pagehide'));
    await sleep(60);
    profile.local.clear();
    for (let i = 0; i < window.localStorage.length; i++) {
      const k = window.localStorage.key(i);
      profile.local.set(k, window.localStorage.getItem(k));
    }
    // jsdom takes the document away at once. Work of the app that settles
    // later finds no page; that is the closed tab, not a failure.
    gone = true;
    channels.forEach((c) => c.close());
    window.close();
  };
  await until(() => $('.composer-input') || $('#init-error.is-visible'), 'app boot', 20000);
  if (!$('.composer-input')) throw new Error('app did not start: ' + $('#init-error').textContent + ' ' + errors.join(' | '));
  return {
    window, document, $, $$, until, click, byText, fill, key, setFile, close, errors, clipboard, downloads, media, profile,
    bootMs: performance.now() - t0,
    idb: () => readStore(profile),
    ls: (k) => window.localStorage.getItem(k),
  };
}

/** Every [key, value] in the app's IndexedDB store. */
export function readStore(profile) {
  return new Promise((resolve, reject) => {
    const open = profile.idb.open('harness');
    open.onerror = reject;
    open.onsuccess = () => {
      const db = open.result;
      const out = [];
      if (!db.objectStoreNames.contains('kv')) { db.close(); resolve(out); return; }
      const cursor = db.transaction('kv').objectStore('kv').openCursor();
      cursor.onsuccess = () => {
        const cur = cursor.result;
        if (!cur) { db.close(); resolve(out); return; }
        out.push([cur.key, cur.value]);
        cur.continue();
      };
    };
  });
}

export function reporter(label) {
  let failures = 0;
  let total = 0;
  return {
    check(name, ok, detail) {
      total++;
      if (!ok) failures++;
      console.log((ok ? 'PASS ' : 'FAIL ') + name + (!ok && detail !== undefined ? ' -- ' + detail : ''));
      if (!ok && process.env.GITHUB_ACTIONS) console.log(`::error title=${label}::${name} -- ${String(detail || '').replace(/\n/g, ' ').slice(0, 800)}`);
    },
    done() {
      console.log(`${label}: ${total - failures}/${total} ${failures ? 'FAILED' : 'PASS'}`);
      return failures;
    },
  };
}
