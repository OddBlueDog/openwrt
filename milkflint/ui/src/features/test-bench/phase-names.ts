import { tx } from '@/i18n/core';
// Each kind of phase's name, for text (phases.ts adds its look).
import type { Phase, PhaseKind } from './api';

export const phaseNames: Record<PhaseKind, string> = {
  get idle(): string {
    return tx('test-bench', 'phase.idle');
  },
  get wan_down(): string {
    return tx('test-bench', 'phase.wanDown');
  },
  get wan_up(): string {
    return tx('test-bench', 'phase.wanUp');
  },
  get wan_both(): string {
    return tx('test-bench', 'phase.wanBoth');
  },
  get connect(): string {
    return tx('test-bench', 'phase.connect');
  },
  get d2d(): string {
    return tx('test-bench', 'phase.d2d');
  },
  get dns(): string {
    return tx('test-bench', 'phase.dns');
  },
  get household(): string {
    return tx('test-bench', 'phase.household');
  },
  get cooldown(): string {
    return tx('test-bench', 'phase.cooldown');
  },
};

export const phaseName = (p: Pick<Phase, 'kind' | 'label'>): string => p.label ?? phaseNames[p.kind];
