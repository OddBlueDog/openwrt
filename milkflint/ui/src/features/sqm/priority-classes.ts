import { tx } from '@/i18n/core';
// CAKE exports tins low to high. These indices do not depend on the
// sort order in the rule editor, or on an access point's QoS map.
export const classNames = {
  get 0(): string {
    return tx('sqm', 'priorityClasses.background');
  },
  get 1(): string {
    return tx('sqm', 'priorityClasses.normal');
  },
  get 2(): string {
    return tx('sqm', 'queues.tin.video');
  },
  get 3(): string {
    return tx('sqm', 'priorityClasses.voiceGames');
  },
};
export const classOrder = [3, 2, 1, 0] as const;
export type ClassIndex = (typeof classOrder)[number];
export const directions = ['Download', 'Upload'] as const;
export function sideLabel(side: Side): string {
  return side === 'Download' ? tx('sqm', 'direction.download') : tx('sqm', 'direction.upload');
}
export type Side = (typeof directions)[number];
export const colors = ['var(--chart-4)', 'var(--chart-3)', 'var(--chart-2)', 'var(--chart-1)'] as const;
