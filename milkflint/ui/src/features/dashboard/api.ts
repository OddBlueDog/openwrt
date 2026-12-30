import { tx } from '@/i18n/core';
import { z } from 'zod';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import type { Entry } from './layout';
import type { LineSpeed } from './traffic-map/model';

/** Two minutes of 2-second metrics recorded in RAM on the router (milkflint.home history). */
export type HomeHistory = MilkflintReply<'milkflint.home', 'history'>;
export type HomeHistorySample = HomeHistory['samples'][number];

/** The router's live 2-second metrics over the last two minutes, kept in RAM whether or not a page is open. */
export function getHomeHistory(since = 0): Promise<HomeHistory> {
  return call('milkflint.home', 'history', { since });
}

// The dashboard feature's rpcd plugin (source/feed/milkflint-ui/files/features/dashboard/).
const sensorSample = z.object({
  /** epoch seconds */
  t: z.number(),
  /** °C by sensor name, as in milkflint.stats' temperatures */
  c: z.record(z.string(), z.number()),
});
export type SensorSample = z.output<typeof sensorSample>;

const sensorHistory = z.object({
  now: z.number(),
  /** seconds between samples; null before the recorder's first one */
  interval: z.number().nullable(),
  samples: z.array(sensorSample),
});
export type SensorHistory = z.output<typeof sensorHistory>;

/** The name prefix of the sample sensors `pnpm dev` shows when the router (the VM) has none (src/dev/sample-sensors.ts). */
export const SAMPLE_SENSOR = 'dev-sample-';

/** The router's temperatures over the last hour, recorded on the router whether or not a page is open. */
export function getSensorHistory(): Promise<SensorHistory> {
  return call('milkflint.sensors', 'history', { since: 0 }, sensorHistory);
}

// Home's layout, the same for every device. The reply is data from outside:
// the page reads it only through parseLayout (layout.ts), never as it is.
// With none saved the router answers {}, which reaches the page as no data at all.

/** The layout the user saved, as the router keeps it; undefined while Home follows the theme's. */
export async function getHomeLayout(): Promise<unknown> {
  return (await call('milkflint.home', 'get', {})).widgets;
}

/** Saves the user's layout for every device (each widget and its size, in order); undefined goes back to the theme's. */
export async function setHomeLayout(widgets: readonly Entry[] | undefined): Promise<void> {
  const args = widgets === undefined ? {} : { widgets: widgets.map(({ id, size }) => ({ id, size })) };
  const reply = await call('milkflint.home', 'set', args);
  if ('error' in reply) throw new Error(tx('dashboard', 'api.error.notSaved', { error: reply.error }));
}

// The internet line's speed as typed on the traffic map, the same for every device.

/** What was typed, each way (kbit/s); empty while nothing was. */
export async function getLineSpeed(): Promise<LineSpeed> {
  const { down, up } = await call('milkflint.line', 'get', {});
  return { down: down ?? undefined, up: up ?? undefined };
}

/** Keeps the line's speed; a way left out is forgotten. */
export async function setLineSpeed({ down, up }: LineSpeed): Promise<void> {
  const args = { ...(down === undefined ? {} : { down }), ...(up === undefined ? {} : { up }) };
  const reply = await call('milkflint.line', 'set', args);
  if ('error' in reply) throw new Error(tx('dashboard', 'api.theRouterDidntSaveTheLineSpeed', { error: reply.error }));
}
