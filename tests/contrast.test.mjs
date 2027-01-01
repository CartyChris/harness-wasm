// Both palettes of crates/client/style.css, measured: text needs 4.5:1 on the
// surfaces it appears on (WCAG AA). Run with `node --test tests/contrast.test.mjs`.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const css = readFileSync(new URL('../crates/client/style.css', import.meta.url), 'utf8');
const vars = (block) => Object.fromEntries([...block.matchAll(/--([\w-]+):\s*(#[0-9a-f]{3,6})/gi)].map((m) => [m[1], m[2]]));
const from = (marker) => css.slice(css.indexOf(marker), css.indexOf('}', css.indexOf(marker)));
const dark = vars(from(':root {'));
const light = { ...dark, ...vars(from(':root[data-theme="light"] {')) };

const rgb = (h) => (h.length === 4 ? [...h.slice(1)].map((c) => c + c) : h.slice(1).match(/../g)).map((x) => parseInt(x, 16));
const mix = (a, b, share) => a.map((v, i) => v * share + b[i] * (1 - share));
function luminance(c) {
  const [r, g, b] = c.map((v) => { const s = v / 255; return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function ratio(a, b) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

// [text, surface] or [text, tint, share of the tint, surface under it].
const PAIRS = [
  ...['bg', 'bg-raised', 'bg-raised-2', 'bg-sunk', 'user-bubble'].flatMap((s) => [['text', s], ['text-dim', s]]),
  ...['bg', 'bg-raised', 'bg-sunk'].flatMap((s) => [['text-faint', s], ['accent', s], ['danger', s], ['warn', s], ['info', s], ['ok', s]]),
  ...['code', 'hc', 'hs', 'hn', 'hk', 'hf', 'ht', 'ha'].map((c) => [c, 'bg-sunk']),
  ['on-accent', 'accent-strong'], ['on-accent', 'danger-strong'],
  ['add-text', 'ok', 0.1, 'bg-sunk'], ['del-text', 'danger', 0.1, 'bg-sunk'],
  ['accent-text', 'accent', 0.14, 'bg'], ['warn-text', 'warn', 0.12, 'bg'], ['danger-text', 'danger', 0.12, 'bg'],
  ['ok', 'ok', 0.12, 'bg-raised'], ['danger', 'danger', 0.12, 'bg-raised'], ['accent', 'accent', 0.14, 'bg-raised'],
  ['text-dim', 'accent', 0.14, 'bg-raised'], ['text-dim', 'accent', 0.14, 'bg-sunk'],
];

for (const [name, palette] of [['dark', dark], ['light', light]]) {
  test(`${name} palette: text is readable on every surface it sits on`, () => {
    const low = [];
    for (const [fg, a, share, under] of PAIRS) {
      const surface = share ? mix(rgb(palette[a]), rgb(palette[under]), share) : rgb(palette[a]);
      const r = ratio(rgb(palette[fg]), surface);
      if (r < 4.5) low.push(`${fg} on ${share ? a + ' ' + share * 100 + '% over ' + under : a}: ${r.toFixed(2)}`);
    }
    assert.deepEqual(low, []);
  });
}
