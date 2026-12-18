// The Roles settings' app allowlist, as data for a display-only preview.
// The host decides what a role may use; this file only says what a set of
// recorded grants would show against the apps currently eligible.
// Design: access-design/design.md (v3 · Guest resources and delivery contract).
// - null is the legacy "all eligible apps" grant; [] is "none".
// - An explicit grant that is not among the eligible apps is shown as unavailable.
// - With explicit grants a newly installed app is not allowed unless an explicit grant names it.
// - No role or preset is known by name; only app IDs are compared, exact case.

/** What a role's recorded grants would allow among the currently eligible apps. */
export interface AppGrantPreview {
  allowed: string[];
  unavailable: string[];
}

function uniqueInOrder(ids: readonly string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const id of ids) {
    if (seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

/**
 * Preview a role's app allowlist against the apps that are eligible right now.
 *
 * `grants` is the role's recorded app grant list: `null` for the legacy grant
 * meaning all currently eligible apps, `[]` for none, or explicit app IDs in
 * the role's order. `eligible` is the host's list of app IDs that exist and
 * can be granted today.
 *
 * Explicit IDs keep their grants order, deduplicated. Eligible apps not named
 * by an explicit grant are left out of both lists (denied by default).
 * Inputs are never mutated or reused in the result.
 */
export function previewApps(grants: readonly string[] | null, eligible: readonly string[]): AppGrantPreview {
  const available = uniqueInOrder(eligible);
  if (grants === null) {
    return { allowed: available, unavailable: [] };
  }
  const availableSet = new Set(available);
  const allowed: string[] = [];
  const unavailable: string[] = [];
  for (const id of uniqueInOrder(grants)) {
    if (availableSet.has(id)) allowed.push(id);
    else unavailable.push(id);
  }
  return { allowed, unavailable };
}
