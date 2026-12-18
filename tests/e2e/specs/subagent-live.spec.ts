import { test, expect, expectWebRtc, send, shown, newChat } from '../support/world';

test.use({ scenario: { scripts: { ling: [
  { tool: 'Task', args: { target_agent_id: 'ling', task: 'Check both probes' } },
  { tool: 'Bash', args: { cmd: 'echo first; sleep 6' } },
  { tool: 'Bash', args: { cmd: 'echo second; sleep 2' } },
  { text: 'Probes finished.' },
  { text: 'Checks complete.' },
] } } });

test('a live child keeps updating after switching sessions', async ({ page, world, httpRequests }) => {
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await newChat(page).click();
  await send(page, 'Test both probes.');
  const title = page.getByTitle('Check both probes', { exact: true });
  const bash = page.getByTestId('subagent-detail').locator('[data-testid="tool-call"][data-tool="Bash"]');
  await title.click();
  await expect(bash.first()).toHaveAttribute('data-status', 'running');

  const rows = page.getByTestId('session-row');
  await rows.filter({ hasText: 'Ferry notes' }).click();
  await expect(shown(page, 'Every thirty minutes on Sundays.')).toHaveCount(1);
  await rows.filter({ hasText: 'Test both probes.' }).click();
  await expect(title).toBeVisible();
  if (!(await page.getByTestId('subagent-detail').isVisible())) await title.click();
  await expect(bash.first()).toHaveAttribute('data-status', 'running');
  await expect(bash.first()).toHaveAttribute('data-status', 'done');
  await expect(bash.nth(1)).toHaveAttribute('data-status', 'running');
  await expect(bash.nth(1)).toHaveAttribute('data-status', 'done');
});
