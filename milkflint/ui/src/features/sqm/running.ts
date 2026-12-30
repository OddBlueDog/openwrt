import { tx } from '@/i18n/core';
import { midSentence } from '@/i18n/intl';
// Whether CAKE runs as the Smart Queue page saved it: tc's qdiscs
// (milkflint.sqm_status) against the internet's queue. sqm-scripts reports a
// start as done even when tc refused a CAKE (downloads then pass unshaped),
// and a save it didn't pick up leaves the old CAKE running, so the page
// compares, per direction: a CAKE where there should be one and none where
// there shouldn't, its kind (one CAKE or multi-queue) and its speed.
import type { CakeQdisc } from '@/lib/api/stats';
import { bool, type Section, str } from '@/lib/api/uci';
import { formatBitrate } from '@/lib/format';
import { words } from './gso';

import { ifbOf } from './cake';
export { ifbOf } from './cake';

/** A device's CAKE: a plain one at its root, or multi-queue CAKE's root. */
function rootCake(qdiscs: readonly CakeQdisc[], device: string): CakeQdisc | undefined {
  return qdiscs.find((q) => q.dev === device && (q.kind === 'cake_mq' || q.parent === undefined));
}

const kindName = (kind: CakeQdisc['kind']): string =>
  kind === 'cake_mq' ? tx('sqm', 'running.multiQueueCAKE') : tx('sqm', 'running.oneCAKE');

/**
 * What's not as saved, as sentences; none when it all is. A queue without
 * an interface isn't started by sqm, so nothing is expected of it.
 */
export function shapingProblems(queue: Section | undefined, qdiscs: readonly CakeQdisc[]): string[] {
  const device = str(queue, 'interface');
  if (queue === undefined || device === undefined) return [];
  const on = bool(queue, 'enabled');
  const useMq = bool(queue, 'use_mq');
  const egress = str(queue, 'use_mq_egress');
  // a varying line's speed is moved as it goes (./varying.ts)
  const varying = bool(queue, 'autorate');
  const directions = [
    {
      name: tx('sqm', 'running.downloads'),
      dev: ifbOf(device),
      kbit: Number(str(queue, 'download') ?? '0'),
      // sqm makes the ifb with a queue per CPU for multi-queue
      kind: useMq ? 'cake_mq' : 'cake',
      // whether the speed moves: autorate-ingress is CAKE setting its own
      autorate: varying || words(str(queue, 'iqdisc_opts')).includes('autorate-ingress'),
    },
    {
      name: tx('sqm', 'running.uploads'),
      dev: device,
      kbit: Number(str(queue, 'upload') ?? '0'),
      // multi-queue only where the device sends on several queues (pppoe-wan has one): either then
      kind: (egress === undefined ? useMq : egress === '1') ? undefined : 'cake',
      autorate: varying,
    },
  ] as const;

  const problems: string[] = [];
  for (const d of directions) {
    // sqm shapes a direction whose speed isn't 0
    const want = on && Number.isFinite(d.kbit) && d.kbit > 0;
    const cake = rootCake(qdiscs, d.dev);
    if (want && cake === undefined) {
      problems.push(tx('sqm', 'running.arentShapedTheresNoCAKEOn', { name: d.name, dev: d.dev }));
    } else if (!want && cake !== undefined) {
      problems.push(
        tx('sqm', 'running.cAKEStillShapesOnThough', {
          value: midSentence(d.name),
          dev: d.dev,
          value2: on ? tx('sqm', 'running.theirSpeedIs0') : tx('sqm', 'running.smartQueueIsOff'),
        }),
      );
    } else if (cake !== undefined) {
      if (d.kind !== undefined && cake.kind !== d.kind)
        problems.push(tx('sqm', 'running.runNotAsSaved', { name: d.name, value: kindName(cake.kind), value2: kindName(d.kind) }));
      const bandwidth = cake.options?.bandwidth;
      const bits = typeof bandwidth === 'number' ? bandwidth * 8 : 0;
      if (!d.autorate && (typeof bandwidth === 'number' || bandwidth === 'unlimited') && Math.round(bits / 1000) !== d.kbit) {
        problems.push(
          tx('sqm', 'running.areShapedAtNotTheSaved', {
            name: d.name,
            value: bits === 0 ? tx('sqm', 'running.noLimit') : formatBitrate(bits),
            value2: formatBitrate(d.kbit * 1000),
          }),
        );
      }
    }
  }
  return problems;
}
