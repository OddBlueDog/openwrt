import { tx } from '@/i18n/core';
// The security modes the Wi-Fi pages offer: the stock firmware's choices
// (OpenWrt's `encryption` values, before any '+cipher').
export const securityOptions = [
  {
    value: 'sae-mixed',
    label: 'WPA2-PSK/WPA3-SAE',
    get hint(): string {
      return tx('wifi', 'security.saeMixed.hint');
    },
  },
  {
    value: 'sae',
    label: 'WPA3-SAE',
    get hint(): string {
      return tx('wifi', 'security.sae.hint');
    },
  },
  {
    value: 'psk2',
    label: 'WPA2-PSK',
    get hint(): string {
      return tx('wifi', 'security.psk2.hint');
    },
  },
  {
    value: 'psk-mixed',
    label: 'WPA/WPA2-PSK',
    get hint(): string {
      return tx('wifi', 'security.pskMixed.hint');
    },
  },
  {
    value: 'none',
    get label(): string {
      return tx('wifi', 'security.none.label');
    },
    get hint(): string {
      return tx('wifi', 'security.none.hint');
    },
  },
] as const;

// The `encryption` values that use WPA3-SAE, the ones set in LuCI included:
// wifi-scripts' iface.uc makes them auth_type sae, psk-sae or psk-sae-compat.
const saeModes: readonly string[] = ['sae', 'psk3', 'sae-mixed', 'psk3-mixed', 'sae-compat'];

/** Whether a Wi-Fi password is a raw WPA2 key rather than one to work a key out from. */
export const isRawKey = (key: string): boolean => /^[0-9a-fA-F]{64}$/.test(key);

/**
 * What's wrong with a Wi-Fi password for a security mode, if anything. A
 * 64-digit hex key is a raw WPA2 key, and OpenWrt hands hostapd any
 * 64-character key as one even for WPA3, where SAE can't use it: hostapd
 * starts the network anyway and every WPA3 join fails.
 */
export function keyError(encryption: string, key: string): string | undefined {
  if (encryption === 'none' || (key.length >= 8 && key.length <= 63)) return undefined;
  if (!isRawKey(key)) return tx('wifi', 'key.error.length');
  if (saeModes.includes(encryption)) return tx('wifi', 'key.error.hexSae');
  return undefined;
}

/** `encryption` values that are WPA2-PSK with CCMP: these need no change. */
const WPA2 = ['psk2', 'psk2+ccmp', 'psk2+aes'];

/** Whether an `encryption` value is WPA2 with CCMP, which extra passwords need. */
export const isWpa2 = (encryption: string): boolean => WPA2.includes(encryption);
