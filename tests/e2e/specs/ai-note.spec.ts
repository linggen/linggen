// The line over every thread that says who the person talks to (ui/src/components/AiNote.tsx): it stands at the top, in both
// languages, wide and narrow, covers nothing, and leaves the message box where it is.
// Pictures are taken too when AI_NOTE_SHOTS_DIR names a folder.
import { mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { test, expect, expectWebRtc, composer } from '../support/world';

const DIR = process.env.AI_NOTE_SHOTS_DIR;
const SESSION = 'sess-1790000002-c0ac7ed2';

test('the line names Yinyue once she is here, and the message box does not move for it', async ({ page, world, httpRequests }) => {
  await page.goto(`${world.url}/?session=${SESSION}`);
  await expectWebRtc(page, httpRequests);
  const note = page.getByTestId('ai-note');
  await expect(note).toHaveText('Ling and Yinyue are AI, not people.Safety');
  await expect(note.getByRole('link', { name: 'Safety' })).toHaveAttribute('href', 'https://linggen.dev/safety');
  const box = () => composer(page).boundingBox();
  const withIt = await box();
  await note.evaluate((el) => { el.style.display = 'none'; });
  expect(await box()).toEqual(withIt);

  rmSync(path.join(world.linggenHome, 'account.toml')); // signed out: she is not here
  await expect(note).toHaveText('Ling is an AI, not a person.Safety');
});

for (const lang of ['en', 'zh'] as const) {
  test(`it is whole, wide and narrow, light and dark, in large text: ${lang}`, async ({ page, world, httpRequests }) => {
    await page.goto(`${world.url}/?session=${SESSION}&lang=${lang}`);
    await expectWebRtc(page, httpRequests);
    const note = page.getByTestId('ai-note');
    await expect(note).toHaveText(lang === 'zh' ? 'Ling 和银月是 AI，不是真人。安全' : 'Ling and Yinyue are AI, not people.Safety');
    // A browser at 200 % gives the page half the pixels: a 700 x 900 window read in large text.
    for (const [name, width, height] of [['wide', 1400, 900], ['narrow', 420, 900], ['large', 350, 450]] as const) {
      await page.setViewportSize({ width, height });
      for (const colorScheme of ['light', 'dark'] as const) {
        await page.emulateMedia({ colorScheme });
        await expect(note).toBeInViewport({ ratio: 1 });
        expect(await note.evaluate((el) => el.scrollWidth <= el.clientWidth + 1), name).toBe(true);
        await expect(composer(page)).toBeInViewport({ ratio: 1 });
        if (!DIR) continue;
        mkdirSync(DIR, { recursive: true });
        await page.waitForTimeout(400);
        await page.screenshot({ path: path.join(DIR, `mac-${lang}-${name}-${colorScheme}.png`) });
      }
    }
  });
}
