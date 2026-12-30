import { tx } from '@/i18n/core';
// Home at a glance: one word or number for each thing that matters (the
// internet, how responsive it is, the Wi-Fi, the devices), as the status
// tiles (tiles.tsx) show them. Plain data, so the tests check it.
import type { Sample, Status } from '@/features/network-quality/api';
import { formatNumber } from '@/lib/format';
import type { Route } from '@/lib/router';
import { responsiveness, type Tone } from './model';
import type { Dashboard } from './use-dashboard';

export interface Glance {
  title: string;
  /** The one word or number. */
  value: string;
  /** A few words beside it, if any. */
  detail?: string;
  /** Its state's dot (or "!" for trouble where the theme asks); undefined for a plain count. */
  tone: Tone | 'off' | undefined;
  /** The page it opens. */
  route: Route;
}

/** Network Quality's samples, as Home polls them. */
export interface LiveInput {
  data?: { status: Pick<Status, 'enabled' | 'now'>; samples: readonly Sample[] } | undefined;
  error?: unknown;
}

/** In access point mode the way out is the LAN's default route, to the main router; IPv6's only when there's no other. */
export function mainRouter(lan: Dashboard['lan']): string | undefined {
  const next = (all: string): string | undefined => lan?.route?.find((r) => r.target === all && r.mask === 0)?.nexthop;
  return next('0.0.0.0') ?? next('::');
}

export function internetGlance(d: Pick<Dashboard, 'wan' | 'lan'>, ap: boolean): Glance {
  if (ap) {
    const online = d.lan?.up === true && mainRouter(d.lan) !== undefined;
    return {
      title: tx('dashboard', 'glance.mainRouter'),
      value: online ? tx('dashboard', 'state.connected') : tx('dashboard', 'state.notConnected'),
      tone: online ? 'success' : 'destructive',
      route: 'mode',
    };
  }
  const online = d.wan?.up === true;
  return {
    title: tx('dashboard', 'glance.internet'),
    value:
      d.wan === undefined
        ? tx('dashboard', 'state.notSetUp')
        : online
          ? tx('dashboard', 'state.online')
          : tx('dashboard', 'state.offline'),
    tone: d.wan === undefined ? 'off' : online ? 'success' : 'destructive',
    route: 'internet',
  };
}

export function wifiGlance(d: Pick<Dashboard, 'radios'>): Glance {
  // a band with no network switched on is off by choice, not down; one waiting on DFS/CAC is pending, not down
  const on = d.radios.filter((r) => !r.off);
  const down = on.filter((r) => !r.up && r.pending !== true);
  return {
    title: 'Wi-Fi',
    value:
      on.length === 0
        ? tx('dashboard', 'state.off')
        : down.length === 0
          ? tx('dashboard', 'state.on')
          : tx('dashboard', 'glance.bandDown', { count: down.length }),
    tone: on.length === 0 ? 'off' : down.length === 0 ? 'success' : 'warning',
    route: 'wifi',
  };
}

export function devicesGlance(d: Pick<Dashboard, 'clients' | 'wired'>): Glance {
  return {
    title: tx('dashboard', 'glance.devices'),
    value: formatNumber(d.clients.length + (d.wired ?? 0)),
    detail: tx('dashboard', 'glance.devices.detail'),
    tone: undefined,
    route: 'clients',
  };
}

export function responsivenessGlance(live: LiveInput): Glance {
  const at = { title: tx('dashboard', 'glance.responsiveness'), route: 'network-quality' } as const;
  if (live.data === undefined)
    return live.error === undefined
      ? { ...at, value: tx('dashboard', 'glance.measuring'), tone: 'info' }
      : { ...at, value: tx('dashboard', 'glance.unavailable'), tone: 'off' };
  if (!live.data.status.enabled) return { ...at, value: tx('dashboard', 'state.off'), tone: 'off' };
  const r = responsiveness(live.data.samples, live.data.status.now);
  const typical = r.recent.typical;
  return {
    ...at,
    value: typical === undefined ? '—' : `${String(Math.round(typical))} ms`,
    detail: r.state.label,
    tone: r.state.tone,
  };
}
