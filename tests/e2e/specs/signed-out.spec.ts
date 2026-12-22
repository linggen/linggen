// Yinyue belongs to an account (doc/agent-spec.md § Appearing only once met):
// the page takes her off the moment the Mac signs out and puts her back when
// it signs in, with no reload.
import { rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test, expect, expectWebRtc, composer } from '../support/world';

test('she leaves the page at a sign-out and comes back at a sign-in', async ({ page, world, request, httpRequests }) => {
  const account = path.join(world.linggenHome, 'account.toml');
  const her = page.getByTitle('Talk to Yinyue');
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await expect(her).toBeVisible();

  rmSync(account);
  await expect(her).toHaveCount(0);
  await expect(composer(page)).toBeVisible();

  // The page may have read it before the engine's own watch did (`met_watch`).
  const told = async () => {
    const topic = await (await request.get(`${world.url}/api/topic/latest?topic=mac&op=agents`)).json();
    return topic.payload.agents.find((a: { id: string }) => a.id === 'yinyue').present;
  };
  await expect.poll(told).toBe(false);
  writeFileSync(account, 'api_token = "test-token"\n');
  await expect(her).toBeVisible();
});
