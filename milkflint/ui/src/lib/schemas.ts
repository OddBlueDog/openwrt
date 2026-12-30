import { tx } from '@/i18n/core';
// Field schemas more than one form uses. Each takes its message from the
// caller, since pages word the same rule their own way; a rule only one
// form has stays in that feature's model.ts.
import { z } from 'zod';

// ---- IPv4 addresses ----
// The router's software takes an address in one form only: musl's inet_pton
// (netifd, dnsmasq, odhcpd, nft, the WireGuard tools) refuses a part written
// with a leading zero, and what reads one with inet_aton or strtol takes it
// as octal (010 is 8). So an address typed into a form is plain dotted
// decimal, and one whose only fault is a leading zero says how to write it.
// Reading is another matter: ipToInt (lib/api/network.ts) still reads a
// saved 192.168.1.020 as 192.168.1.20, so a page shows it with this error.

const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;

/** An IPv4 address as the router takes it: four parts of 0–255, no leading zeros (192.168.1.20, never 192.168.1.020). */
export function isIpv4(v: string): boolean {
  return IPV4.test(v);
}

/** Four numbers with dots between, however written: an address to the router, never a name. */
export function looksLikeIpv4(v: string): boolean {
  return /^\d+(\.\d+){3}$/.test(v);
}

/**
 * An address, or one with its prefix length, without its leading zeros
 * ("192.168.1.020" -> "192.168.1.20", "10.0.0.01/24" -> "10.0.0.1/24"),
 * when they're all that's wrong with it; undefined otherwise.
 */
export function withoutLeadingZeros(v: string): string | undefined {
  const m = /^(\d+(?:\.\d+){3})(?:\/(\d+))?$/.exec(v);
  if (m === null) return undefined;
  const parts = (m[1] ?? '').split('.').map(Number);
  if (parts.some((p) => p > 255) || (m[2] !== undefined && Number(m[2]) > 32)) return undefined;
  const plain = `${parts.join('.')}${m[2] === undefined ? '' : `/${String(Number(m[2]))}`}`;
  return plain === v ? undefined : plain;
}

/** The message for something typed with leading zeros, given it written without them. */
export function writeWithoutZeros(plain: string): string {
  return tx('api', 'schemas.writeItWithoutLeadingZeros', { plain });
}

/** "Write it without leading zeros: 192.168.1.20." for an address whose only fault is that; undefined for any other. */
export function leadingZerosError(v: string): string | undefined {
  const plain = withoutLeadingZeros(v);
  return plain === undefined ? undefined : writeWithoutZeros(plain);
}

/** A typed IPv4 address's problem: none (undefined), its leading zeros, or anything else (`message`). */
export function ipv4Error(v: string, message: string): string | undefined {
  return isIpv4(v) ? undefined : (leadingZerosError(v) ?? message);
}

/**
 * A typed list's problem, given what `ok` takes: none (undefined), `message`
 * when an entry isn't one at all, else the first one's leading zeros.
 */
export function addressListError(list: readonly string[], ok: (v: string) => boolean, message: string): string | undefined {
  const hints = list.filter((v) => !ok(v)).map(leadingZerosError);
  if (hints.length === 0) return undefined;
  return hints.every((h) => h !== undefined) ? hints[0] : message;
}

/** A dotted IPv4 address as the router takes it; one with leading zeros is told how to write it. */
export function ipv4(message: string | (() => string)): z.ZodString {
  return z.string().superRefine((v, ctx) => {
    const error = ipv4Error(v, typeof message === 'string' ? message : message());
    if (error !== undefined) ctx.addIssue({ code: 'custom', message: error });
  });
}

/** An IPv4 address (as a number) in 10/8, 172.16/12 or 192.168/16. */
export function isPrivateIpv4(ip: number): boolean {
  const a = Math.floor(ip / 2 ** 24);
  const b = Math.floor(ip / 2 ** 16) % 256;
  return a === 10 || (a === 172 && b >= 16 && b < 32) || (a === 192 && b === 168);
}

/** A MAC address written with colons: aa:bb:cc:dd:ee:ff, either case. */
export function isMac(v: string): boolean {
  return /^([0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(v);
}

export function mac(message: string): z.ZodString {
  return z.string().refine(isMac, message);
}

/** A port (1–65535) or a range of them, 8000-8010 (or fw4's 8000:8010). */
export function isPortOrRange(v: string): boolean {
  const m = /^(\d{1,5})(?:[-:](\d{1,5}))?$/.exec(v);
  if (m === null) return false;
  const a = Number(m[1]);
  const b = m[2] === undefined ? a : Number(m[2]);
  return a >= 1 && b <= 65535 && b >= a;
}

export function portOrRange(message: string): z.ZodString {
  return z.string().refine(isPortOrRange, message);
}
