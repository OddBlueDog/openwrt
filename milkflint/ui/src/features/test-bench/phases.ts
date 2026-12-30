import { listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// How each kind of phase looks: a colour from the charts' palette (download
// blue, upload rust, as the CPU lanes use them) for its bar and its icon, an
// icon and a name.
import {
  ArrowDownIcon,
  ArrowDownUpIcon,
  ArrowUpIcon,
  CableIcon,
  GlobeIcon,
  HouseIcon,
  type LucideIcon,
  PauseIcon,
  RadioTowerIcon,
  SnowflakeIcon,
} from 'lucide-react';
import type { Phase, PhaseKind } from './api';
import { phaseNames } from './phase-names';

export const phaseStyle: Record<PhaseKind, { name: string; icon: LucideIcon; bar: string; tone: string }> = {
  idle: {
    get name(): string {
      return phaseNames.idle;
    },
    icon: PauseIcon,
    bar: 'bg-muted-foreground/35',
    tone: 'text-muted-foreground',
  },
  wan_down: {
    get name(): string {
      return phaseNames.wan_down;
    },
    icon: ArrowDownIcon,
    bar: 'bg-chart-2',
    tone: 'text-chart-2',
  },
  wan_up: {
    get name(): string {
      return phaseNames.wan_up;
    },
    icon: ArrowUpIcon,
    bar: 'bg-chart-1',
    tone: 'text-chart-1',
  },
  wan_both: {
    get name(): string {
      return phaseNames.wan_both;
    },
    icon: ArrowDownUpIcon,
    bar: 'bg-[color-mix(in_oklab,var(--chart-1)_50%,var(--chart-2))]',
    tone: 'text-chart-2',
  },
  connect: {
    get name(): string {
      return phaseNames.connect;
    },
    icon: CableIcon,
    bar: 'bg-chart-3/50',
    tone: 'text-chart-3',
  },
  d2d: {
    get name(): string {
      return phaseNames.d2d;
    },
    icon: RadioTowerIcon,
    bar: 'bg-chart-3',
    tone: 'text-chart-3',
  },
  dns: {
    get name(): string {
      return phaseNames.dns;
    },
    icon: GlobeIcon,
    bar: 'bg-chart-4',
    tone: 'text-chart-4',
  },
  household: {
    get name(): string {
      return phaseNames.household;
    },
    icon: HouseIcon,
    bar: 'bg-primary',
    tone: 'text-primary',
  },
  cooldown: {
    get name(): string {
      return phaseNames.cooldown;
    },
    icon: SnowflakeIcon,
    bar: 'bg-muted-foreground/15',
    tone: 'text-muted-foreground',
  },
};

/** 65_000 -> "1:05" */
export function clockText(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  return `${String(Math.floor(s / 60))}:${String(s % 60).padStart(2, '0')}`;
}

/** Who does what in a phase, in words: "Mac downloads", "iPhone sends to Mac". */
export function phaseRoles(p: Phase, names: ReadonlyMap<string, string>): string {
  const name = (id: string): string => names.get(id) ?? id;
  const by = (role: string): string[] =>
    Object.entries(p.roles)
      .filter(([, r]) => r === role)
      .map(([id]) => name(id));
  const list = (xs: string[]): string =>
    xs.length <= 2 ? listFormat().format(xs) : tx('test-bench', 'roles.devices', { count: xs.length });
  switch (p.kind) {
    case 'wan_down':
    case 'wan_up':
    case 'wan_both': {
      const role = p.kind === 'wan_down' ? 'down' : p.kind === 'wan_up' ? 'up' : 'both';
      const who = by(role);
      const key = p.kind === 'wan_down' ? 'roles.download' : p.kind === 'wan_up' ? 'roles.upload' : 'roles.both';
      return who.length === 0 ? '' : tx('test-bench', key, { who: list(who), count: who.length });
    }
    case 'd2d': {
      const [a, b] = p.pair ?? [];
      if (a === undefined || b === undefined) return '';
      return p.dir === 'ba'
        ? tx('test-bench', 'phases.sendsTo', { value: name(b), value2: name(a) })
        : p.dir === 'both'
          ? tx('test-bench', 'phases.andSendBothWays', { value: name(a), value2: name(b) })
          : tx('test-bench', 'phases.sendsTo', { value: name(a), value2: name(b) });
    }
    case 'connect':
      return tx('test-bench', 'roles.connect');
    case 'dns':
      return tx('test-bench', 'roles.dns');
    case 'household':
      return tx('test-bench', 'roles.household');
    case 'idle':
      return tx('test-bench', 'roles.idle');
    case 'cooldown':
      return tx('test-bench', 'roles.cooldown');
  }
}
