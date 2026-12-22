// A page that fell behind lost events for good: the engine tells it so
// (`run` / `resync`, src/server/rtc/peer), and it loads its chat again.
import { test, expect, expectWebRtc, expectTurnOver, newChat, send, shown, holdReplies } from '../support/world';

test.use({ scenario: { scripts: { ling: [{ text: 'The reply nobody streamed.' }] } } });

/** Keep the page's control channel, so the test can speak on it as the engine does. */
function keepControlChannel() {
  const create = RTCPeerConnection.prototype.createDataChannel;
  RTCPeerConnection.prototype.createDataChannel = function (label, init) {
    const dc = create.call(this, label, init);
    if (label === 'control') (window as unknown as { __control: RTCDataChannel }).__control = dc;
    return dc;
  };
}

test('told it fell behind, the page shows the whole reply and is free again', async ({ page, world, httpRequests }) => {
  await page.addInitScript(keepControlChannel);
  // The chat's own events never arrive, as when the engine dropped them.
  await page.addInitScript(holdReplies, { events: true });
  await page.goto(world.url);
  await expectWebRtc(page, httpRequests);
  await newChat(page).click();
  await send(page, 'Say it once.');
  await expect.poll(async () => (await world.calls()).length).toBe(1);
  await page.waitForTimeout(1500); // the reply is saved; the page heard none of it
  await expect(shown(page, 'The reply nobody streamed.')).toHaveCount(0);

  await page.evaluate(() => {
    const data = JSON.stringify({
      id: 'run-resync-1', seq: 1, rev: 1, ts_ms: Date.now(), kind: 'run', phase: 'resync',
      session_id: 'global', data: { reason: 'broadcast_lag', lagged_count: 3 },
    });
    (window as unknown as { __control: RTCDataChannel }).__control.dispatchEvent(new MessageEvent('message', { data }));
  });
  // Well before the page's own 15 s check of a stuck turn.
  await expect(shown(page, 'The reply nobody streamed.')).toHaveCount(1, { timeout: 6000 });
  await expectTurnOver(page);
});
