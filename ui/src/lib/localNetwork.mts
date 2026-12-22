/**
 * What Settings → Phone says while macOS keeps Linggen off the local network.
 * The engine decides the state (`server/local_network.rs`); the words are the
 * page's, their Chinese in strings-zh.ts.
 */
export type LocalNetwork = 'unknown' | 'allowed' | 'blocked';

export const LOCAL_NETWORK_BLOCKED =
  'Phones on your Wi-Fi can’t find this Mac. Allow Linggen in System Settings › Privacy & Security › Local Network.';
export const OPEN_SETTINGS = 'Open System Settings';

/** The line to show, or null: only for a sure refusal, and only while this
 *  Mac is open to phones at all. */
export function localNetworkNotice(info: { lan_live: boolean; local_network?: LocalNetwork }): string | null {
  return info.lan_live && info.local_network === 'blocked' ? LOCAL_NETWORK_BLOCKED : null;
}
