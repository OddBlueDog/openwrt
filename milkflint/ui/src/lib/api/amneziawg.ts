// AmneziaWG configuration shared by Remote access, provider imports and saved
// profiles. WireGuard keys still come from the router's wg utility.
import { z } from 'zod';
import { str, type Section } from './uci';

export const awgFields = [
  'Jc',
  'Jmin',
  'Jmax',
  'S1',
  'S2',
  'S3',
  'S4',
  'H1',
  'H2',
  'H3',
  'H4',
  'I1',
  'I2',
  'I3',
  'I4',
  'I5',
] as const;
export const awgSchema = z.partialRecord(z.enum(awgFields), z.string());
export type Awg = z.infer<typeof awgSchema>;

/** Keep generated profiles compatible with the original AmneziaWG apps.
 * Separate ranges keep the headers distinct and S1 + 56 different from S2. */
export function newAwg(): Awg {
  const random = (start: number, size: number): string =>
    String(start + ((crypto.getRandomValues(new Uint32Array(1))[0] ?? 0) % size));
  const header = (n: number): string => random(5 + n * 500_000_000, 500_000_000);
  return {
    Jc: random(4, 9),
    Jmin: '8',
    Jmax: '80',
    S1: random(40, 85),
    S2: random(15, 75),
    H1: header(0),
    H2: header(1),
    H3: header(2),
    H4: header(3),
  };
}

function packet(value: string): boolean {
  // The optional I fields describe a packet as a sequence of literal bytes,
  // counters, timestamps and random data. Only pass the supported tag syntax.
  if (value.length === 0 || value.length > 4096) return false;
  let bytes = 0;
  for (const tag of value.split(/(?=<)/)) {
    if (/^<[ct]>$/.test(tag)) bytes += 4;
    else if (/^<b 0x(?:[0-9a-fA-F]{2})+>$/.test(tag)) bytes += (tag.length - 6) / 2;
    else {
      const length = /^<r[cd]? ([1-9]\d{0,3})>$/.exec(tag)?.[1];
      if (length === undefined) return false;
      bytes += Number(length);
    }
  }
  return bytes > 0 && bytes <= 1280;
}

/** No partial header sets, overlapping ranges, impossible sizes or extra
 * config lines. A provider can omit the optional packet and padding fields. */
export function validAwg(a: Awg): boolean {
  const within = (v: string | undefined, max: number): boolean => v === undefined || (/^\d{1,4}$/.test(v) && Number(v) <= max);
  if (!within(a.Jc, 128) || !within(a.Jmin, 1279) || !within(a.Jmax, 1280)) return false;
  const count = Number(a.Jc ?? 0);
  if ((a.Jmin !== undefined || a.Jmax !== undefined || count > 0) && !(Number(a.Jmin) <= Number(a.Jmax))) return false;
  if (!within(a.S1, 1132) || !within(a.S2, 1188) || !within(a.S3, 1216) || !within(a.S4, 128)) return false;
  if (Number(a.S1 ?? 0) + 56 === Number(a.S2 ?? 0)) return false;
  const ranges: { low: number; high: number }[] = [];
  for (const h of [a.H1, a.H2, a.H3, a.H4]) {
    if (h === undefined || !/^\d{1,10}(?:-\d{1,10})?$/.test(h)) return false;
    const [start, end = start] = h.split('-');
    const low = Number(start),
      high = Number(end);
    if (low < 1 || high > 0xffffffff || low > high || ranges.some((r) => low <= r.high && high >= r.low)) return false;
    ranges.push({ low, high });
  }
  return [a.I1, a.I2, a.I3, a.I4, a.I5].every((v) => v === undefined || packet(v));
}

export function awgLines(a?: Awg): string[] {
  return a === undefined ? [] : awgFields.flatMap((k) => (a[k] === undefined ? [] : [`${k} = ${a[k]}`]));
}

export const isWireGuard = (proto: string | undefined): boolean => proto === 'wireguard' || proto === 'amneziawg';
const option = (key: string): string => 'awg_' + key.toLowerCase();

export function readAwg(section: Section | undefined): Awg | undefined {
  if (str(section, 'proto') !== 'amneziawg') return undefined;
  const a: Awg = {};
  for (const k of awgFields) {
    const value = str(section, option(k));
    if (value !== undefined) a[k] = value;
  }
  return a;
}

/** Empty options are removed by sectionChanges, including when switching
 * to plain WireGuard or to a provider that sends fewer parameters. */
export function awgOptions(a?: Awg): Record<string, string> {
  return Object.fromEntries(awgFields.map((k) => [option(k), a?.[k] ?? '']));
}
