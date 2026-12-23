import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { VIEW_MESSAGE, viewLanding, viewMessage } from '../src/lib/appView.mts';

test('a view reaches a page that is up by message, and loads one that is not', () => {
  assert.equal(viewLanding(false, 'lingtian'), 'load');
  // The repeat launch of the same view: the open frame is told, not reloaded.
  assert.equal(viewLanding(true, 'lingtian'), 'tell');
  assert.equal(viewLanding(true, undefined), 'none');
  assert.equal(viewLanding(false, undefined), 'none');
  assert.deepEqual(viewMessage('lingtian'), { type: 'linggen:view', view: 'lingtian' });
  assert.equal(VIEW_MESSAGE, 'linggen:view');
});

test('the tabs decide a view through the one rule, and a frame that is up keeps its address', () => {
  const tabs = readFileSync(new URL('../src/apps/AppTabs.tsx', import.meta.url), 'utf8');
  assert.match(tabs, /viewLanding\(/);
  // `views` (the frame's `?view=`) changes only for a frame not up yet.
  const sets = [...tabs.matchAll(/setViews\(/g)].length;
  assert.equal(sets, 1, 'one place sets a frame\'s first view');
  assert.match(tabs, /landing === 'load'\) setViews/);
});

import { embedLanding } from '../src/lib/appView.mts';

test("a tap in an app's own chat, in a browser: its own app is told the view, another app opens as a tab", () => {
  // 灵境's chat, her 「去灵田」: the game page it sits in moves to the field — no launch, no second tab.
  assert.deepEqual(embedLanding({ skill: 'lingjing', url: '/apps/lingjing/scripts/index.html?view=lingtian' }, 'lingjing'), { to: 'page', view: 'lingtian' });
  assert.deepEqual(embedLanding({ skill: 'lingjing', url: '/apps/lingjing/scripts/index.html' }, 'lingjing'), { to: 'page', view: undefined });
  assert.deepEqual(embedLanding({ skill: 'apple-shifu', url: '/apps/apple-shifu/scripts/doctor.html?view=files' }, 'lingjing'), { to: 'tab' });
  assert.deepEqual(embedLanding({ skill: 'lingjing', url: 'https://example.com/' }, 'lingjing'), { to: 'tab' });
  assert.deepEqual(embedLanding({ skill: 'lingjing', url: '/apps/lingjing/x.html?view=lingtian' }, ''), { to: 'tab' }, 'a chat bound to no app');
});

test('the embed opens through the one door, and its chat bridge hands the view to the page', () => {
  const host = readFileSync(new URL('../src/lib/appHost.ts', import.meta.url), 'utf8');
  // The browser embed is decided in openApp (the one place that opens an app), before the surfaces that open nothing.
  const embed = host.indexOf("where === 'embed' && !event && !inShell()) return openFromEmbed(launch)");
  const refuse = host.indexOf("if (where !== 'main'");
  assert.ok(embed > 0 && embed < refuse, 'the embed is routed before the refusal');
  assert.match(host, /embedLanding\(launch, embedSkill\(\)\)/);
  assert.match(host, /event: 'view', payload: \{ view: landing\.view \}/);
  const bridge = readFileSync(new URL('../../shared/chat-bridge.js', import.meta.url), 'utf8');
  assert.match(bridge, /view\(payload\) \{[\s\S]{0,160}window\.postMessage\(\{ type: 'linggen:view', view: payload\.view \}, window\.location\.origin\)/);
  // The row's tap reaches openApp through the one tap (tapOffer → offerTap's deps).
  const tap = readFileSync(new URL('../src/lib/offerTap.ts', import.meta.url), 'utf8');
  assert.match(tap, /open: openAppLater,/);
  // The browser tab is opened in the click, by the one place that opens an app; the page follows (a popup blocker refuses a tab after a wait).
  assert.match(host, /const tab = opensBrowserTab\(skill\) \? window\.open\('', '_blank'\) : null;/);
  assert.match(host, /openApp\(\{ skill, url, tab \}\)/);
});
