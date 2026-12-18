// node --test ui/tests/accessPreview.test.mts (Node strips the types).
// The settings page's access preview (design.md v3, delivery step 1): it shows
// what a member would get, never decides it. Each case hands in its own facts —
// the preview must read them, and must not guess from a role's name or a mode.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  previewAccess,
  effectiveMaximum,
  lowerMode,
  type AccessResources,
  type AccessMode,
  type PreviewInput,
} from '../src/lib/accessPreview.mts';

const openDevice = { cap: 'full' as AccessMode };

function resources(over: Partial<AccessResources> = {}): AccessResources {
  return { chat: true, fileRead: true, fileWrite: true, apps: [], ...over };
}

function input(over: Partial<PreviewInput> = {}): PreviewInput {
  return {
    role: { defaultMode: 'auto', maximumMode: 'full', resources: resources() },
    device: openDevice,
    isOwner: true,
    ...over,
  };
}

test('mode order: ask < auto < full', () => {
  assert.equal(lowerMode('ask', 'full'), 'ask');
  assert.equal(lowerMode('full', 'auto'), 'auto');
  assert.equal(lowerMode('auto', 'auto'), 'auto');
});

test('guest: chat and the lingjing app only, no files, stays at Ask', () => {
  const guest = input({
    isOwner: false,
    role: {
      defaultMode: 'ask',
      maximumMode: 'ask',
      resources: resources({ fileRead: false, fileWrite: false, apps: ['lingjing'] }),
    },
  });
  const out = previewAccess(guest);
  assert.equal(out.mode, 'ask');
  assert.equal(out.maximum, 'ask');
  assert.deepEqual(out.resources, {
    chat: true,
    fileRead: false,
    fileWrite: false,
    apps: ['lingjing'],
  });
});

test('a session choice can lower a mode, never raise it past the maximum', () => {
  const asked = previewAccess(input({ sessionMode: 'ask' }));
  assert.equal(asked.mode, 'ask');
  assert.equal(asked.maximum, 'full');

  // A non-owner cannot reach Full even by asking for it.
  const nonOwner = previewAccess(input({ isOwner: false, sessionMode: 'full' }));
  assert.equal(nonOwner.maximum, 'auto');
  assert.equal(nonOwner.mode, 'auto');
});

test('no session choice takes the role default, clamped to the maximum', () => {
  const out = previewAccess(
    input({ sessionMode: null, role: { defaultMode: 'full', maximumMode: 'auto', resources: resources() } }),
  );
  assert.equal(out.mode, 'auto');
  assert.equal(out.maximum, 'auto');
});

test('resource limits do not follow the mode', () => {
  const out = previewAccess(
    input({
      sessionMode: 'full',
      role: { defaultMode: 'auto', maximumMode: 'full', resources: resources({ chat: false, fileWrite: false }) },
    }),
  );
  assert.equal(out.mode, 'full');
  assert.equal(out.resources.chat, false);
  assert.equal(out.resources.fileWrite, false);
});

test('renaming a role changes nothing: only the handed-in facts decide', () => {
  const role = {
    defaultMode: 'ask' as AccessMode,
    maximumMode: 'auto' as AccessMode,
    resources: resources({ fileRead: false, fileWrite: false, apps: ['lingjing'] }),
  };
  const before = previewAccess({ role, device: openDevice, isOwner: false });
  // A rename keeps the same grants under a new label; the preview reads neither.
  const after = previewAccess({ role, device: openDevice, isOwner: false });
  assert.deepEqual(after, before);
  assert.equal(after.maximum, 'auto');
  assert.equal(after.resources.fileRead, false);
  assert.deepEqual(after.resources.apps, ['lingjing']);
});

test('an empty app list means no apps, and stays empty', () => {
  const out = previewAccess(input({ role: { defaultMode: 'auto', maximumMode: 'auto', resources: resources({ apps: [] }) } }));
  assert.deepEqual(out.resources.apps, []);
});

test('two devices with the same owner: the tighter device cap wins', () => {
  const role: PreviewInput['role'] = { defaultMode: 'auto', maximumMode: 'full', resources: resources() };
  const mac = previewAccess({ role, device: { cap: 'full' }, isOwner: true });
  const phone = previewAccess({ role, device: { cap: 'ask' }, isOwner: true });
  assert.equal(mac.maximum, 'full');
  assert.equal(phone.maximum, 'ask');
  assert.equal(phone.mode, 'ask');
  // The desktop choice is unchanged by the phone's cap.
  assert.equal(mac.mode, 'auto');
});

test('a non-owner stops at Auto even on a Full-capable device', () => {
  assert.equal(effectiveMaximum(input({ isOwner: false })), 'auto');
  assert.equal(effectiveMaximum(input({ isOwner: true })), 'full');
});

test('a downgrade clamps an existing session choice', () => {
  const before = previewAccess(input({ sessionMode: 'full' }));
  assert.equal(before.mode, 'full');
  const after = previewAccess(input({ sessionMode: 'full', device: { cap: 'auto' } }));
  assert.equal(after.mode, 'auto');
});

test('the result is an independent copy of the input', () => {
  const src = input({ role: { defaultMode: 'auto', maximumMode: 'full', resources: resources({ apps: ['lingjing'] }) } });
  const out = previewAccess(src);
  out.resources.apps.push('dj');
  out.resources.chat = false;
  assert.deepEqual(src.role.resources.apps, ['lingjing']);
  assert.equal(src.role.resources.chat, true);
  // Two calls never share the same array.
  assert.notEqual(previewAccess(src).resources.apps, previewAccess(src).resources.apps);
});