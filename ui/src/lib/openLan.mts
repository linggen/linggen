/**
 * Settings → People → Open network: the switch that lets anyone on this
 * machine's network in as the owner, with no pairing (`GET/PUT /api/open-lan`,
 * `server/api/open_lan.rs`). The engine says whether it is on, whether the
 * asker is at this machine (where alone it is set), and the one sentence to
 * show while it is on (`warning`, the same words `ling status` prints).
 *
 * Every other sentence the section shows is in `WORDS`: at most twenty words
 * in all (tests/openLan.test.mts holds that, and a Chinese entry for each).
 */

export interface OpenLanReply {
  on: boolean;
  /** The one who asks is at this machine itself — only there is it set. */
  at_this_mac: boolean;
  /** Shown while on: who can come in, and how to turn it off. */
  warning: string;
}

/** The section's own words; the warning comes from the engine. */
export const WORDS = {
  title: 'Open network',
  off: 'Off. Only paired devices come in.',
  switch: 'Let anyone on this network in',
};
