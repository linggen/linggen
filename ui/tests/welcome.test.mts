// node --test ui/tests/*.test.mts (Node strips the types).
// Ling's welcome: the page draws what the engine said, and nothing else.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { asksUnderGreeting, welcomeDraws, questionsLeft, ringsGreeting, welcomeOrder, type WelcomeView } from '../src/lib/welcome.mts';

const view = (stage: WelcomeView['stage'], asked: WelcomeView['asked'] = [], can_speak = false): WelcomeView => ({ stage, asked, can_speak });
const home = { home: true, empty: true, busy: false };

test('the card stands in the empty home chat until her first words are there', () => {
  assert.equal(welcomeDraws(view('welcome'), home), 'card');
  assert.equal(welcomeDraws(view('welcome'), { ...home, empty: false }), null);
  assert.equal(welcomeDraws(view('welcome'), { ...home, home: false }), null);
  assert.equal(welcomeDraws(view('asking'), home), 'card', 'she is about to speak, or said nothing');
  assert.equal(welcomeDraws(view('over'), home), null);
  assert.equal(welcomeDraws(null, home), null);
});

test('the questions follow her greeting, step aside while a turn runs, and go once all are asked', () => {
  assert.equal(welcomeDraws(view('asking'), { ...home, empty: false }), 'questions');
  assert.equal(welcomeDraws(view('asking'), { ...home, empty: false, busy: true }), null);
  assert.deepEqual(questionsLeft(view('asking', ['yinyue'])), ['different', 'what_can_i_do']);
  assert.equal(welcomeDraws(view('asking', ['different', 'what_can_i_do', 'yinyue']), { ...home, empty: false }), null);
});

test('the page rings for her greeting only when she can answer, at home', () => {
  assert.equal(ringsGreeting(view('welcome', [], true), true), true);
  assert.equal(ringsGreeting(view('welcome', [], false), true), false);
  assert.equal(ringsGreeting(view('welcome', [], true), false), false);
  assert.equal(ringsGreeting(view('asking', [], true), true), false);
});

test('the pills put the story and the lessons first, the rest in the bar order', () => {
  const bar = ['cfo', 'apple-shifu', 'dj', 'health', 'lingjing', 'lingyu'].map((name) => ({ name }));
  assert.deepEqual(welcomeOrder(bar).map((a) => a.name), ['lingjing', 'lingyu', 'cfo', 'apple-shifu', 'dj', 'health']);
  assert.deepEqual(welcomeOrder([{ name: 'cfo' }]).map((a) => a.name), ['cfo']);
});

test('a later day\'s name field and tip stand under the thread, also once the welcome is over', () => {
  const at = { home: true, empty: false, busy: false };
  const tip = { id: 'lingjing', door: 'lingjing' } as unknown as WelcomeView['tip'];
  assert.equal(asksUnderGreeting({ ...view('over'), tip }, at), true);
  assert.equal(asksUnderGreeting({ ...view('asking'), tip }, at), true);
  assert.equal(asksUnderGreeting(view('over'), at), false, 'nothing to show');
  assert.equal(asksUnderGreeting({ ...view('over'), tip }, { ...at, busy: true }), false, 'a turn runs');
  assert.equal(asksUnderGreeting({ ...view('over'), ask_name: true }, at), true);
  assert.equal(asksUnderGreeting({ ...view('asking'), ask_survey: true }, at), true);
  assert.equal(asksUnderGreeting({ ...view('over'), ask_survey: true }, at), false, 'they answered her');
});
