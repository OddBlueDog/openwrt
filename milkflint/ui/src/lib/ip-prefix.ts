// Shared by the priority finder and banIP. Prefixes are compared as
// bytes so abbreviated IPv6 spellings have the same meaning.
/** An IPv4 or IPv6 address's bytes, or null. */
export function ipBytes(a: string): number[] | null {
  if (/^(\d{1,3}\.){3}\d{1,3}$/.test(a)) {
    const b = a.split('.').map(Number);
    return b.every((x) => x <= 255) ? b : null;
  }
  if (!/^[0-9a-f:]+$/i.test(a) || !a.includes(':')) return null;
  const halves = a.split('::');
  if (halves.length > 2) return null;
  const words = (s: string | undefined): string[] => (s === undefined || s === '' ? [] : s.split(':'));
  const head = words(halves[0]);
  const tail = words(halves[1]);
  if ([...head, ...tail].some((w) => !/^[0-9a-f]{1,4}$/i.test(w))) return null;
  const fill = 8 - head.length - tail.length;
  if (halves.length === 1 ? fill !== 0 : fill < 1) return null;
  const all = [...head, ...Array<string>(halves.length === 1 ? 0 : fill).fill('0'), ...tail];
  return all.flatMap((w) => {
    const v = parseInt(w, 16);
    return [v >> 8, v & 0xff];
  });
}

export interface Net {
  bytes: number[];
  bits: number;
}

export function parseNet(s: string): Net | null {
  const m = /^([0-9a-fA-F:.]+)(?:\/(\d{1,3}))?$/.exec(s);
  if (m === null) return null;
  const bytes = ipBytes(m[1] ?? '');
  if (bytes === null) return null;
  const bits = m[2] === undefined ? bytes.length * 8 : Number(m[2]);
  return bits <= bytes.length * 8 ? { bytes, bits } : null;
}

/** Whether two networks (or addresses) share an address. */
export function overlaps(a: Net | null, z: Net | null): boolean {
  if (a === null || z === null) return false;
  if (a.bytes.length !== z.bytes.length) return false;
  let bits = Math.min(a.bits, z.bits);
  for (let i = 0; bits > 0; i++, bits -= 8) {
    const mask = bits >= 8 ? 0xff : (0xff << (8 - bits)) & 0xff;
    if (((a.bytes[i] ?? 0) & mask) !== ((z.bytes[i] ?? 0) & mask)) return false;
  }
  return true;
}
