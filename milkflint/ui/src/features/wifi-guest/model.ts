import { tx } from '@/i18n';
// What the Wi-Fi pages share about a network's Wi-Fi: the radios, a band's
// name, security and password, the QR code that joins it, a new password.
// The guest networks themselves are subnets now, read and written by
// Subnets & VLANs' model (../vlans/vnet.ts), which Guest Wi-Fi uses too.
import { type Section, str } from '@/lib/api/uci';

export interface Radio {
  name: string;
  band: string;
  /** Turned on in Radios & SSIDs: a guest network on it only runs while it is. */
  on: boolean;
  /** The oldest standard a device needs to join any network on it (require_mode: n, ac or ax); unset lets every one join. */
  requireMode?: string | undefined;
}

/** A band's network name, security and password. */
export interface Creds {
  ssid: string;
  /** OpenWrt's `encryption` up to its first '+'. */
  encryption: string;
  /** A cipher set in LuCI (the rest of `encryption`), kept as it is. */
  cipher: string;
  key: string;
}

export function bandLabel(band: string): string {
  const ghz = band === '2g' ? 2.4 : band === '5g' ? 5 : band === '6g' ? 6 : undefined;
  return ghz === undefined ? band : tx('wifi-guest', 'band.label', { ghz });
}

/** Easy to read out and type on a phone: three groups of four, no look-alike characters. */
export function generateKey(): string {
  const chars = 'abcdefghijkmnpqrstuvwxyz23456789';
  const s = [...crypto.getRandomValues(new Uint8Array(12))].map((b) => chars[b % chars.length] ?? 'a').join('');
  return `${s.slice(0, 4)}-${s.slice(4, 8)}-${s.slice(8)}`;
}

export function credsOf(s: Section | undefined, fallback: Creds): Creds {
  if (s === undefined) return fallback;
  const [encryption = 'none', ...cipher] = (str(s, 'encryption') ?? 'none').split('+');
  return { ssid: str(s, 'ssid') ?? '', encryption, cipher: cipher.join('+'), key: str(s, 'key') ?? '' };
}

/** A QR code to join a network: its text, the name it joins, and its band when the bands differ. */
export interface JoinCode {
  key: string;
  ssid: string;
  band: string | undefined;
  /** The security and password, as OpenWrt has them (for wifiQrText). */
  encryption: string;
  password: string;
  /** Its name isn't in scans: the code tells the phone to join it anyway. */
  hidden: boolean;
}
