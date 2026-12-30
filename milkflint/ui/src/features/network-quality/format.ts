// How the Network quality page writes a time: one decimal under 10 ms.
import { tx } from '@/i18n/core';
import { formatNumber } from '@/lib/format';

export const ms = (v: number): string => tx('network-quality', 'unit.ms', { value: formatNumber(v, v < 10 ? 1 : 0) });
