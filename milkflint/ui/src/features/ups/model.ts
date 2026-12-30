// What the UPS panel, Home's widget and About say of a UPS, and its settings.
import { z } from 'zod';
import { tx } from '@/i18n/core';
import { bool, type Change, type Section, sectionChanges, str } from '@/lib/api/uci';
import { formatDurationShort, formatNumber, formatPercent } from '@/lib/format';
import type { UpsStatus } from './api';

export interface UpsState {
  tone: 'success' | 'warning' | 'destructive';
  label: string;
}

/** What the router runs from, or what's wrong with the UPS itself. */
export function upsState(s: UpsStatus): UpsState {
  if (s.link === 'lost') return { tone: 'warning', label: tx('ups', 'state.lost') };
  if (s.link === 'unsupported') return { tone: 'warning', label: tx('ups', 'state.unsupported') };
  switch (s.power) {
    case 'low':
      return { tone: 'destructive', label: tx('ups', 'state.low') };
    case 'battery':
      return { tone: 'warning', label: tx('ups', 'state.battery') };
    case 'mains':
      return { tone: 'success', label: tx('ups', 'state.mains') };
  }
}

/** "18m left" while it runs from the battery and the UPS says how long. */
export function timeLeft(s: UpsStatus): string | undefined {
  if (s.link !== 'connected' || s.power === 'mains' || s.runtime === null) return undefined;
  return tx('ups', 'left', { time: formatDurationShort(s.runtime) });
}

/** "12% (48 W)", or the share alone when the UPS doesn't say what it can carry. */
export function loadText(s: UpsStatus): string | undefined {
  if (s.load === null) return undefined;
  // over 100% is an overload, which formatPercent would hide
  const share = s.load > 100 ? `${formatNumber(s.load)}%` : formatPercent(s.load / 100);
  return s.watts === null ? share : tx('ups', 'loadWatts', { share, watts: formatNumber(s.watts) });
}

/** What needs doing about the UPS, the most pressing first. */
export function upsWarnings(s: UpsStatus): string[] {
  const warnings: string[] = [];
  if (s.link === 'lost') warnings.push(tx('ups', 'warning.lost'));
  if (s.link === 'unsupported') warnings.push(tx('ups', 'warning.unsupported'));
  if (s.drives_unmounted) warnings.push(tx('ups', 'warning.drives'));
  if (s.overload) warnings.push(tx('ups', 'warning.overload'));
  if (s.replace) warnings.push(tx('ups', 'warning.replace'));
  return warnings;
}

export interface UpsFigure {
  id: 'charge' | 'runtime' | 'load' | 'input' | 'battery';
  label: string;
  value: string;
}

/** The readings the UPS gives, in the panel's order. */
export function upsFigures(s: UpsStatus): UpsFigure[] {
  const volts = (v: number | null): string | undefined =>
    v === null ? undefined : tx('ups', 'volts', { volts: formatNumber(v, 1) });
  const all: { id: UpsFigure['id']; label: string; value: string | undefined }[] = [
    { id: 'charge', label: tx('ups', 'figure.charge'), value: s.charge === null ? undefined : formatPercent(s.charge / 100) },
    { id: 'runtime', label: tx('ups', 'figure.runtime'), value: s.runtime === null ? undefined : formatDurationShort(s.runtime) },
    { id: 'load', label: tx('ups', 'figure.load'), value: loadText(s) },
    { id: 'input', label: tx('ups', 'figure.input'), value: volts(s.input_volts) },
    { id: 'battery', label: tx('ups', 'figure.battery'), value: volts(s.battery_volts) },
  ];
  return all.filter((f): f is UpsFigure => f.value !== undefined);
}

/** The number boxes keep to these limits themselves (NumberInput), so there are no messages to write. */
export const upsFormSchema = z.object({
  unmount: z.boolean(),
  flush: z.boolean(),
  percent: z.number().int().min(5).max(95),
  minutes: z.number().int().min(1).max(120),
});

export type UpsForm = z.output<typeof upsFormSchema>;

/** As the monitor has them when nothing is saved (ups/model.rs, Settings::default). */
const DEFAULTS: UpsForm = { unmount: true, flush: true, percent: 15, minutes: 3 };

export function toForm(sections: readonly Section[]): UpsForm {
  const saved = sections.find((s) => s['.name'] === 'ups');
  const number = (option: 'percent' | 'minutes'): number => {
    const value = upsFormSchema.shape[option].safeParse(Number(str(saved, option)));
    return value.success ? value.data : DEFAULTS[option];
  };
  return {
    unmount: bool(saved, 'unmount', DEFAULTS.unmount),
    flush: bool(saved, 'flush', DEFAULTS.flush),
    percent: number('percent'),
    minutes: number('minutes'),
  };
}

/** Only what isn't at its default is written, so a router back at the defaults has no section for it. */
export function toChanges(sections: Section[], form: UpsForm): Change[] {
  const flag = (option: 'unmount' | 'flush'): string | undefined =>
    form[option] === DEFAULTS[option] ? undefined : form[option] ? '1' : '0';
  const number = (option: 'percent' | 'minutes'): string | undefined =>
    form[option] === DEFAULTS[option] ? undefined : String(form[option]);
  return sectionChanges('milkflint', sections, 'ups', {
    unmount: flag('unmount'),
    flush: flag('flush'),
    percent: number('percent'),
    minutes: number('minutes'),
  });
}
