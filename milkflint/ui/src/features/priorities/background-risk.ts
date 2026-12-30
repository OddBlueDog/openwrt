import type { SqmData } from '../sqm/model';
import { usesMultiQueue } from '../sqm/multi-queue';
import type { PriorityForm } from './model';

/**
 * Whether something these settings send to Background shares a multi-queue
 * CAKE with calls and games. Downloads follow the main switch. A separate
 * upload override can still matter on hardware with several transmit queues.
 */
export function backgroundRisk(f: PriorityForm, { form, pppoe, priority }: SqmData, uploadOverride = false): boolean {
  return (
    form.enabled &&
    (uploadOverride ||
      usesMultiQueue(Math.round(Number(form.downloadMbit) * 1000), f.multiQueue, pppoe !== undefined, priority)) &&
    ((f.automatic && (f.p2p === 'background' || f.downloads === 'background')) ||
      (f.custom && f.rules.some((r) => r.enabled && r.priority === 'background')))
  );
}
