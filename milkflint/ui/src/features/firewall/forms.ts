import { numberFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// What the Firewall page's dialogs share that isn't a component: schedules,
// device labels, lists typed into a field, and the actions the tabs call.
import type { MouseEvent } from 'react';
import { z } from 'zod';
import type { Change } from '@/lib/api/uci';
import type { Device } from './api';
import { type NatRule, type Redirect, type Rule, type Schedule, scheduleDays, type Values, WEEKDAYS } from './model';

export function deviceLabel(d: Device): string {
  return `${d.name ?? tx('firewall', 'device.unnamed')} · ${d.ip ?? d.mac}`;
}

/** Addresses typed with spaces or commas between them. */
export function splitList(value: string): string[] {
  return value
    .split(/[\s,]+/)
    .map((x) => x.trim())
    .filter((x) => x !== '');
}

export const scheduleFormSchema = z.object({
  start: z.string(),
  stop: z.string(),
  /** Mon … Sun */
  days: z.array(z.string()),
});

export type ScheduleForm = z.infer<typeof scheduleFormSchema>;

export const bedtime: ScheduleForm = { start: '22:00', stop: '07:00', days: [...WEEKDAYS] };

export function scheduleError(s: ScheduleForm): string | undefined {
  const time = /^([01]\d|2[0-3]):[0-5]\d$/;
  if (!time.test(s.start) || !time.test(s.stop)) return tx('firewall', 'schedule.error.format');
  if (s.start === s.stop) return tx('firewall', 'schedule.error.same');
  if (s.days.length === 0) return tx('firewall', 'schedule.error.noDays');
  return undefined;
}

/** The hh:mm of a time as fw4 takes it: 7, 7:30 and 07:30:15 too. */
function hourMinute(time: string): string {
  const [h = '', m = ''] = time.split(':');
  return `${h.padStart(2, '0')}:${m.padStart(2, '0')}`;
}

export function scheduleForm(s: Schedule | undefined): ScheduleForm {
  if (s === undefined) return bedtime;
  return {
    start: hourMinute(s.start ?? '00:00'),
    stop: hourMinute(s.stop ?? '23:59'),
    days: scheduleDays(s.weekdays),
  };
}

/** fw4's start_time, stop_time and weekdays; undefined schedule: always (all unset). */
export function scheduleValues(s: ScheduleForm | undefined): Values {
  if (s === undefined) return { start_time: undefined, stop_time: undefined, weekdays: undefined };
  return {
    start_time: `${s.start}:00`,
    stop_time: `${s.stop}:00`,
    weekdays: s.days.length === 7 ? undefined : s.days.join(' '),
  };
}

/** What a dialog for a new rule starts with. */
export interface RulePreset {
  name: string;
  target: 'ACCEPT' | 'REJECT' | 'DROP';
  /** '' for the router */
  src: string;
  dest: string;
  proto: string;
  ports: string;
}

/** What the tabs ask the page to do. */
export interface Actions {
  applying: boolean;
  /** stage and apply with rollback; `done` runs once the router confirmed it */
  apply: (changes: Change[], done?: () => void) => void;
  /** a dialog: undefined edits a new one */
  editForward: (r: Redirect | undefined) => void;
  editRule: (r: Rule | undefined, preset?: RulePreset) => void;
  editNat: (r: NatRule | undefined) => void;
  blockDevice: () => void;
  /** ask first, then apply */
  confirm: (c: { title: string; body: string; action: string; changes: Change[] }) => void;
}

const compact = () => numberFormat({ notation: 'compact', maximumFractionDigits: 1 });

/** A counter for a table cell: 3.4k, 222.9k. */
export function hitsText(n: number | undefined): string {
  return n === undefined ? '–' : compact().format(n).toLowerCase();
}

/**
 * A click anywhere on a table row opens it, as its edit button does, unless
 * the click was on one of the row's own controls (switch, link, grip).
 */
export function rowClick(open: () => void): (e: MouseEvent<HTMLElement>) => void {
  return (e) => {
    if (e.target instanceof Element && e.target.closest('button, a, input, label, [role="switch"]') !== null) return;
    open();
  };
}
