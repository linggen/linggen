// The chat's thinking-effort chip (doc/models.md § effort): it lists only what
// the session's model offers, a choice is the conversation's and survives a
// reload. There is no 自动: the chip always sits on a level, the model's default when none is chosen.
import { test, expect, expectWebRtc } from '../support/world';
import { openModelPanel, pickModel, setThinking } from '../support/session-model';

const FERRY = 'sess-1790000002-c0ac7ed2';
const REASONING = `
[[models]]
id = "reasoning"
provider = "openai"
url = "https://api.openai.com/v1"
model = "gpt-5.4"
api_key = "test-not-a-key"
`;

test.use({ viewport: { width: 1280, height: 1000 }, scenario: { configAppend: REASONING } });

test('the chip appears for a model that offers effort, keeps its choice over a reload, and hides for one that does not', async ({ page, world, httpRequests }) => {
  await page.goto(`${world.url}/?session=${FERRY}&lang=zh`);
  await expectWebRtc(page, httpRequests);
  const model = page.getByTestId('session-model');
  const chip = page.getByTestId('session-effort');

  // The standing model offers none: no chip.
  await expect(model).toBeVisible();
  await openModelPanel(page);
  await expect(chip).toHaveCount(0);

  await pickModel(page, 'gpt-5.4');
  await expect(chip).toBeVisible();
  // Only the model's three levels, on its default (medium) until one is chosen.
  await expect(chip.getByRole('slider')).toHaveAttribute('max', '2');
  await expect(chip).toHaveAttribute('data-choice', 'medium');
  await setThinking(page, 'low');
  await page.reload();
  await expectWebRtc(page, httpRequests);
  await expect(model).toContainText('gpt-5.4');
  await openModelPanel(page);
  await expect(chip).toHaveAttribute('data-choice', 'low');

  // Changing models drops the session override and uses the new model's saved effort.
  await pickModel(page, 'fake-ling-1');
  await expect(chip).toHaveCount(0);
  await pickModel(page, 'gpt-5.4');
  await expect(chip).toHaveAttribute('data-choice', 'medium');
  await setThinking(page, 'high');
});

test('a ChatGPT sign-in row offers low, medium and high before catalog metadata arrives', async ({ page, world, httpRequests }) => {
  await page.goto(`${world.url}/?session=${FERRY}&lang=zh`);
  await expectWebRtc(page, httpRequests);
  await pickModel(page, 'fake-sol-1');
  const chip = page.getByTestId('session-effort');
  await expect(chip).toBeVisible();
  await expect(chip.getByRole('slider')).toHaveAttribute('max', '2');
  await expect(chip).toHaveAttribute('data-choice', 'medium');
  await setThinking(page, 'high');
});

const CLAUDE = `
[[models]]
id = "claude"
provider = "anthropic"
url = "https://api.anthropic.com"
model = "claude-sonnet-5-5"
api_key = "test-not-a-key"
`;

test.describe('the default model is a Claude model', () => {
  test.use({ scenario: { configAppend: CLAUDE, defaultModel: 'claude' } });

  test('the default card offers its five values, and the choice survives a reload', async ({ page, world, httpRequests }) => {
    await page.goto(`${world.url}/settings/models?lang=zh`);
    await expectWebRtc(page, httpRequests);
    const pick = page.getByTestId('default-effort');
    await expect(pick).toBeVisible();
    await expect(pick).toHaveAttribute('data-choice', 'high');
    const slider = pick.getByRole('slider');
    await expect(slider).toHaveAttribute('max', '4');
    await slider.press('End');
    await expect(pick).toHaveAttribute('data-choice', 'max');
    await expect(slider).toBeEnabled();
    await slider.press('ArrowLeft');
    await expect(pick).toHaveAttribute('data-choice', 'xhigh');
    await page.reload();
    await expectWebRtc(page, httpRequests);
    await expect(pick).toHaveAttribute('data-choice', 'xhigh');
    const model = page.getByTestId('default-chat');
    await model.selectOption('fake-sol');
    await expect(pick).toHaveAttribute('data-choice', 'medium');
    await expect(slider).toBeEnabled();
    await slider.press('End');
    await expect(pick).toHaveAttribute('data-choice', 'high');
    await expect(slider).toBeEnabled();
    await model.selectOption('claude');
    await expect(pick).toHaveAttribute('data-choice', 'xhigh');
  });
});
