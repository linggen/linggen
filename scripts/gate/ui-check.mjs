// Release gate: the VM's web UI in a real Chromium, over the SSH tunnel.
//   E2E_DIR=tests/e2e node ui-check.mjs <url> <screenshot.png>
//   … --walk <regex>   (the phone ↔ Mac lane) also opens every page and every settings section, and fails on a text
//                      that matches: another account's mark in front of the Mac's owner.
// Uses tests/e2e's Playwright install. Pass = the React root renders and no
// uncaught page error; prints one JSON line with what the page shows.
import { createRequire } from 'node:module';

const require = createRequire(`${process.env.E2E_DIR}/package.json`);
const { chromium } = require('@playwright/test');
const [url, shot, walkFlag, forbidden] = process.argv.slice(2);
const pages = [];
const leaks = [];

// What each page of the owner's shows, by the page's own list of sections — a section added tomorrow is walked tomorrow.
async function walk(page) {
  const never = new RegExp(forbidden);
  const look = async (name) => {
    await page.waitForTimeout(1_500);
    const text = await page.innerText('body');
    pages.push(name);
    const hit = text.split('\n').find((line) => never.test(line));
    if (hit) leaks.push(`${name}: ${hit.trim().slice(0, 160)}`);
    const own = text.match(/CANARY-A/g)?.length ?? 0;
    if (own) seen.push(name);
  };
  for (const path of ['', 'sessions', 'chat', 'missions/edit', 'settings']) {
    await page.goto(url + path, { waitUntil: 'domcontentloaded', timeout: 30_000 });
    await look(path || 'home');
  }
  // Only what is in front: the home page's own side list is still there, under the settings.
  const sections = await page.evaluate(() => [...document.querySelectorAll('aside button')].flatMap((el) => {
    const r = el.getBoundingClientRect();
    const at = { x: r.x + r.width / 2, y: r.y + r.height / 2, name: el.innerText.trim() };
    return at.name && el.contains(document.elementFromPoint(at.x, at.y)) ? [at] : [];
  }));
  if (!sections.length) errors.push('no settings section found to open');
  for (const { x, y, name } of sections) {
    await page.mouse.click(x, y);
    await look(`settings · ${name}`);
  }
}
const seen = [];   // where the owner's own mark shows: a walk that sees no mark at all proves nothing

const browser = await chromium.launch({ args: ['--mute-audio'] });
const page = await browser.newPage({ viewport: { width: 1400, height: 900 } });
const errors = [];
page.on('pageerror', (e) => errors.push(String(e).slice(0, 200)));
let rendered = false;
try {
  await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 30_000 });
  await page.waitForFunction(() => (document.querySelector('#root')?.children.length ?? 0) > 0, null, { timeout: 30_000 });
  rendered = true;
  await page.waitForTimeout(4_000);
} catch (e) {
  errors.push(String(e).slice(0, 200));
}
if (rendered && walkFlag === '--walk') await walk(page).catch((e) => errors.push(String(e).slice(0, 200)));
const text = (await page.innerText('body').catch(() => '')).replace(/\s+/g, ' ').slice(0, 120);
await page.screenshot({ path: shot }).catch(() => {});
await browser.close();
console.log(JSON.stringify(walkFlag ? { rendered, errors, leaks, seen, pages } : { rendered, errors, text }));
process.exit(rendered && errors.length === 0 && leaks.length === 0 ? 0 : 1);
