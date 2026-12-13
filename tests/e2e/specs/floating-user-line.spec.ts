// The sticky "You: …" banner over the chat names the nearest line of the
// person's that is scrolled above the top (ui/src/components/chat/
// useFloatingUserMessage.ts). A chat not scrolled at all has nothing above:
// a short chat once drew its first line twice, the row and a banner over it
// (spoken-line.spec.ts, about 5 runs in 8, 2026-12-12).
import { test, expect, expectWebRtc, expectTurnOver, send, shown, newChat } from '../support/world';

const long = Array.from({ length: 60 }, (_, i) => `Paragraph ${i + 1} of a long answer.`).join('\n\n');

test.describe('a short chat', () => {
  test.use({ scenario: { scripts: { ling: [{ text: 'A short answer.' }] } } });

  test('shows its line once, with no banner', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await newChat(page).click();
    await send(page, 'Only one line.');
    await expect(shown(page, 'A short answer.')).toHaveCount(1);
    await expectTurnOver(page);
    await page.reload();
    await expect(shown(page, 'A short answer.')).toHaveCount(1);
    await expect(page.getByText('You:', { exact: true })).toHaveCount(0);
    await expect(shown(page, 'Only one line.')).toHaveCount(1);
  });
});

test.describe('a long chat', () => {
  test.use({ scenario: { scripts: { ling: [{ text: long }] } } });

  test('names the line scrolled above the top', async ({ page, world, httpRequests }) => {
    await page.goto(world.url);
    await expectWebRtc(page, httpRequests);
    await newChat(page).click();
    await send(page, 'Tell me a long story.');
    await expect(shown(page, 'Paragraph 60 of a long answer.')).toHaveCount(1);
    await expectTurnOver(page);
    await page.getByText('Paragraph 60 of a long answer.').scrollIntoViewIfNeeded();
    const banner = page.getByText('You:', { exact: true }).locator('..');
    await expect(banner).toHaveText(/Tell me a long story\./);
  });
});
