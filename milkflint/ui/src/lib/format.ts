// Number formatting for the UI, in the language shown (numbers grouped and
// pointed its way, units as it writes them: src/locales/<tag>/units.json).
// Units follow what people expect from routers: bytes in binary (MiB shown
// as "MB"), link and traffic rates in decimal bits.
import { tx } from '@/i18n';
import { formatDurationParts as duration, numberFormat, listFormat } from '@/i18n/intl';

const oneDecimal = (): Intl.NumberFormat => numberFormat({ maximumFractionDigits: 1 });
const noDecimals = (): Intl.NumberFormat => numberFormat({ maximumFractionDigits: 0 });

const BYTE_UNITS = ['byte', 'kilobyte', 'megabyte', 'gigabyte', 'terabyte'] as const;

/** 1536 -> "1.5 KB" (binary steps, as `free` and LuCI show memory). */
export function formatBytes(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  return tx('units', BYTE_UNITS[unit] ?? 'byte', { value: (unit === 0 ? noDecimals() : oneDecimal()).format(value) });
}

const BIT_UNITS = ['bit', 'kbit', 'mbit', 'gbit'] as const;

/** Which of BIT_UNITS a rate is said in: the largest it reaches one of. */
function bitUnit(bitsPerSecond: number): number {
  let unit = 0;
  for (let value = bitsPerSecond; value >= 1000 && unit < BIT_UNITS.length - 1; value /= 1000) unit++;
  return unit;
}

function bitFigure(bitsPerSecond: number, unit: number): string {
  const value = bitsPerSecond / 1000 ** unit;
  return (value >= 100 || unit === 0 ? noDecimals() : oneDecimal()).format(value);
}

/** Bits per second -> "12.3 Mbit/s". */
export function formatBitrate(bitsPerSecond: number): string {
  const unit = bitUnit(bitsPerSecond);
  return tx('units', `rate.${BIT_UNITS[unit] ?? 'bit'}`, { value: bitFigure(bitsPerSecond, unit) });
}

/** A rate against its limit, in the limit's unit, said once: "312 of 825 Mbit/s" (where there's little room). */
export function formatBitrateOf(bitsPerSecond: number, limit: number): string {
  const unit = bitUnit(limit);
  return tx('units', `rateOf.${BIT_UNITS[unit] ?? 'bit'}`, {
    value: bitFigure(bitsPerSecond, unit),
    limit: bitFigure(limit, unit),
  });
}

/** Down and up in one unit, the larger one's, to say once: "271", "8.2", "Mbit/s"; one too small for it is "<0.1", never "0". */
export function formatBitratePair(down: number, up: number): { down: string; up: string; unit: string } {
  const unit = bitUnit(Math.max(down, up));
  const figure = (rate: number): string =>
    unit > 0 && rate > 0 && rate / 1000 ** unit < 0.05 ? '<' + oneDecimal().format(0.1) : bitFigure(rate, unit);
  return { down: figure(down), up: figure(up), unit: tx('units', `rate.${BIT_UNITS[unit] ?? 'bit'}`, { value: '' }).trim() };
}

/** 93784 -> "1d 2h 3m". */
export function formatDuration(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return duration({ days: d, hours: h, minutes: m });
  if (h > 0) return duration({ hours: h, minutes: m });
  if (m > 0) return duration({ minutes: m });
  return duration({ seconds: Math.floor(seconds) });
}

/**
 * A duration for a line that mustn't change length every minute: above a
 * day, days and hours ("3d 15h"); above an hour, hours and minutes.
 */
export function formatDurationShort(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d > 0) return duration({ days: d, hours: h });
  if (h > 0) return duration({ hours: h, minutes: m });
  if (m > 0) return duration({ minutes: m });
  return duration({ seconds: Math.floor(seconds) });
}

export function formatPercent(fraction: number): string {
  return numberFormat({ style: 'percent', maximumFractionDigits: 0 }).format(Math.max(0, Math.min(1, fraction)));
}

export function formatNumber(value: number, decimals = 0): string {
  return numberFormat({ maximumFractionDigits: decimals }).format(value);
}

/** Words in a sentence: "A", "A and B", "A, B and C". */
export function listText(items: readonly string[]): string {
  return listFormat().format(items);
}
