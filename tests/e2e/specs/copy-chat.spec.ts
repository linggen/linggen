// "Copy chat" (the chat's ⋯ menu) says what happened: copied, or not — in the
// page's language.
import { test, expect, expectWebRtc, shown } from '../support/world';
import type { Page } from '@playwright/test';

test.use({ throttleFrames: true });

/** The page's clipboard: kept in `__copied`, or refused when `refuse`. */
function fakeClipboard(refuse: boolean) {
  const w = window as unknown as { __copied: string };
  w.__copied = '';
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: {
      writeText: async (text: string) => {
        if (refuse) throw new Error('clipboard refused');
        w.__copied = text;
      },
    },
  });
}

const CASES = [
  { lang: 'en', refuse: false, says: 'Copied' },
  { lang: 'en', refuse: true, says: 'Failed' },
  { lang: 'zh', refuse: false, says: '已复制' },
  { lang: 'zh', refuse: true, says: '失败' },
];

/** The bar's ⋯ menu, by what it is and not by its words: they change with the language. */
async function openMenu(page: Page) {
  const bar = page.getByTestId('session-bar');
  await bar.locator('button[aria-haspopup="menu"]').last().click();
  return bar.getByTestId('copy-chat');
}

for (const { lang, refuse, says } of CASES) {
  test(`copy chat says ${says}`, async ({ page, world, httpRequests }) => {
    await page.addInitScript(fakeClipboard, refuse);
    await page.goto(`${world.url}/?lang=${lang}`);
    await expectWebRtc(page, httpRequests);
    await page.getByText('Ferry notes').first().click();
    await expect(shown(page, /ferry/i).first()).toBeVisible();
    const copy = await openMenu(page);
    // The word stands for a moment only: keep every one the button showed.
    await copy.evaluate((button) => {
      const words: string[] = [];
      (window as unknown as { __words: string[] }).__words = words;
      new MutationObserver(() => words.push(button.textContent ?? ''))
        .observe(button, { subtree: true, childList: true, characterData: true });
    });
    await copy.click();
    await expect.poll(() => page.evaluate(() => (window as unknown as { __words: string[] }).__words)).toContain(says);
    const text = await page.evaluate(() => (window as unknown as { __copied: string }).__copied);
    expect(text.includes('Linggen Agent Chat Export')).toBe(!refuse);
  });
}
