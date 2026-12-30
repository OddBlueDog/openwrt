// What happens to one DNS answer over time, as the DNS cache card tells it.
//
// dnsmasq holds fresh answers, for each answer's own TTL, and its size setting
// counts records (one site takes several). Expired ones are kept for a time
// counted from when they expired, and each reuse fetches a new answer, which
// starts that clock again. Encrypted DNS does that in dnsproxy, with its own
// memory; the others in dnsmasq (use_stale_cache), in the same room as the
// fresh ones.
import { tx } from '@/i18n';
import { DEFAULT_CACHE_SIZE, type DnsForm } from './model';

export interface CacheStage {
  id: 'fresh' | 'expired' | 'forgotten';
  title: string;
  /** How long the stage lasts; none for the last one, which has no end. */
  lasts: string | undefined;
  /** Whether a device gets its answer from the router at once, or waits for the DNS server. */
  instant: boolean;
  text: string;
}

export const keepLabel = (hours: string): string =>
  hours === '24' || hours === '48'
    ? tx('dns', 'cache.keep.days', { days: Number(hours) / 24 })
    : tx('dns', 'cache.keep.hours', { hours: Number(hours) });

/** The size setting's hint: expired answers only share its room when dnsmasq is the one keeping them. */
export function sizeHint(f: Pick<DnsForm, 'mode' | 'quick'>): string {
  const size = DEFAULT_CACHE_SIZE;
  if (!f.quick) return tx('dns', 'cache.size.hint', { size });
  return f.mode === 'encrypted' ? tx('dns', 'cache.size.hintSeparate', { size }) : tx('dns', 'cache.size.hintShared', { size });
}

/** The HTTPS records setting's hint: it's dnsmasq's, and dnsproxy's cache, when on, keeps every record type anyway. */
export function httpsHint(f: Pick<DnsForm, 'mode' | 'quick'>): string {
  return f.quick && f.mode === 'encrypted' ? tx('dns', 'cache.https.hintProxy') : tx('dns', 'cache.https.hint');
}

/** The stages an answer goes through with these settings, in order; none with the cache off. */
export function cacheStages(f: Pick<DnsForm, 'cacheOn' | 'quick' | 'keepHours'>): CacheStage[] {
  if (!f.cacheOn) return [];
  const fresh: CacheStage = {
    id: 'fresh',
    title: tx('dns', 'cache.stage.fresh.title'),
    lasts: tx('dns', 'cache.stage.fresh.lasts'),
    instant: true,
    text: tx('dns', 'cache.stage.fresh.text'),
  };
  if (!f.quick)
    return [
      fresh,
      {
        id: 'expired',
        title: tx('dns', 'cache.stage.expired.title'),
        lasts: tx('dns', 'cache.stage.expired.notKept'),
        instant: false,
        text: tx('dns', 'cache.stage.expired.dropped'),
      },
    ];
  return [
    fresh,
    {
      id: 'expired',
      title: tx('dns', 'cache.stage.expired.title'),
      lasts: tx('dns', 'cache.stage.expired.lasts', { keep: keepLabel(f.keepHours) }),
      instant: true,
      text: tx('dns', 'cache.stage.expired.text'),
    },
    {
      id: 'forgotten',
      title: tx('dns', 'cache.stage.forgotten.title'),
      lasts: undefined,
      instant: false,
      text: tx('dns', 'cache.stage.forgotten.text'),
    },
  ];
}
