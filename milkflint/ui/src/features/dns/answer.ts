import { tx } from '@/i18n/core';
import { formatLocale } from '@/i18n/intl';
// The DNS page's opening answer, in plain words from the saved settings: who
// your devices ask, where the router sends their lookups, and what the cache
// and protection do. Plain functions, so ui/tests can run them.
import { keepLabel } from './cache-stages';
import { splitAddresses } from './device-dns';
import { blockDotOn, DEFAULT_CACHE_SIZE, type DnsForm, type Mode, serverPicks } from './model';
import { type OutsideDns, outsideName } from './programs';
import { parseExceptions } from './rebind';
import { describe, joinNames, shortName } from './upstreams';

export interface DnsAnswer {
  devices: { who: 'router' | 'own' | 'adguard' | 'outside'; value: string; text: string };
  /** outside: a DNS program set up outside MilkFlint, so whether it encrypts isn't known here. */
  upstream: { value: string; encrypted: boolean; outside?: true; text: string };
  protection: { value: string; text: string };
}

// "Your custom server"; a host name (dns.example) or address stays as written
const capital = (s: string): string => (s.startsWith('your ') ? `Y${s.slice(1)}` : s);

/**
 * `adguard`: AdGuard Home on the router filters the devices' lookups first.
 * `outside`: a DNS program set up outside MilkFlint that their lookups reach
 * (the router's status), in place of dnsmasq or behind it.
 */
export function dnsAnswer(f: DnsForm, routerIp: string, adguard: boolean, outside?: OutsideDns): DnsAnswer {
  const own = [...splitAddresses(f.devices.ipv4), ...splitAddresses(f.devices.ipv6)];
  const devices: DnsAnswer['devices'] = f.devices.own
    ? {
        who: 'own',
        value: tx('dns', 'answer.devices.own.value'),
        text: tx('dns', 'answer.atGuestNetworksKeepUsingTheRouter', { value: own.join(', ') }),
      }
    : outside?.how === 'front'
      ? {
          who: 'outside',
          value: outsideName(outside),
          text: tx('dns', 'answer.devices.outside.text'),
        }
      : adguard
        ? {
            who: 'adguard',
            value: 'AdGuard Home',
            text: tx('dns', 'answer.devices.adguard.text'),
          }
        : {
            who: 'router',
            value: tx('dns', 'answer.devices.router.value'),
            text: tx('dns', 'answer.atItAlsoAnswersNamesOnYour', { routerIp, domain: f.domain }),
          };

  const picks = serverPicks(f);
  const names = picks.map(shortName);
  const upstream: DnsAnswer['upstream'] =
    outside?.how === 'forward'
      ? {
          value: outsideName(outside),
          encrypted: false,
          outside: true,
          text:
            tx('dns', 'answer.onTheRouterAt', { addr: outside.addr, port: String(outside.port) }) +
            (outside.file === undefined || outside.file === null || outside.file === ''
              ? '.'
              : tx('dns', 'answer.from', { file: outside.file })) +
            (f.mode === 'auto' ? '' : tx('dns', 'answer.upstream.outside.also')),
        }
      : f.mode === 'auto'
        ? {
            value: tx('dns', 'answer.upstream.auto.value'),
            encrypted: false,
            text: tx('dns', 'answer.upstream.auto.text'),
          }
        : {
            // two named; more: the first and how many others ("Cloudflare and 3 more")
            value: capital(
              names.length <= 2
                ? joinNames(names)
                : tx('dns', 'answer.andMore', { value: names[0] ?? '', value2: String(names.length - 1) }),
            ),
            encrypted: f.mode === 'encrypted',
            text: describe(f.mode, picks, f.pair, f.proto),
          };

  const size = f.cacheSize === '' ? DEFAULT_CACHE_SIZE : f.cacheSize;
  const cache = !f.cacheOn
    ? tx('dns', 'answer.protection.cacheOff')
    : tx('dns', 'answer.keepsUpToAnswers', {
        value: Number(size).toLocaleString(formatLocale()),
        value2: f.quick ? tx('dns', 'answer.andReusesExpiredOnesForUpTo', { value: keepLabel(f.keepHours) }) : '',
      });
  const caught = f.devices.own
    ? undefined
    : f.intercept
      ? tx('dns', 'answer.protection.catches')
      : tx('dns', 'answer.protection.notCaught');
  const blocked = blockDotOn(f) ? tx('dns', 'answer.blocksTheirOwnDNSOverTLSAnd') : undefined;
  const rebind = f.rebind ? tx('dns', 'answer.protection.rebindOn') : tx('dns', 'answer.protection.rebindOff');
  return {
    devices,
    upstream,
    protection: {
      value: f.cacheOn ? tx('dns', 'answer.protection.on') : tx('dns', 'answer.protection.off'),
      text: [cache, caught, blocked, rebind].filter((x) => x !== undefined).join(' '),
    },
  };
}

/**
 * The DNS servers card's warning while a DNS program set up outside
 * MilkFlint handles lookups: these settings don't decide where they go;
 * `status`, the card's line saying where they do go (none: the settings'
 * own still holds for what reaches dnsmasq).
 */
export function outsideNote(o: OutsideDns, mode: Mode): { title: string; text: string; status?: string } {
  const name = outsideName(o);
  if (o.how === 'front')
    return {
      title: tx('dns', 'outside.front.title', { name }),
      text: tx('dns', 'outside.front.text', { name }),
    };
  return {
    title: tx('dns', 'outside.forward.title', { name }),
    status: tx('dns', 'answer.lookupsGoToSetUpOutsideMilkFlint', {
      name,
      value: mode === 'auto' ? '.' : tx('dns', 'answer.andToTheServersBelow'),
    }),
    text:
      tx('dns', 'answer.itWasSetUpOutsideMilkFlintAnd') +
      (mode === 'auto'
        ? tx('dns', 'answer.choosingServersHereWouldAddThemNext')
        : tx('dns', 'answer.theServersChosenHereGetLookupsToo')) +
      tx('dns', 'answer.changeWhereLookupsGoInItselfOr', { name }),
  };
}

/**
 * What's under the devices card's More settings that isn't at its usual
 * value, so nothing unusual hides behind the fold; undefined when all is.
 */
export function moreSummary(
  f: DnsForm,
  flags: { uncovered: boolean; invalid: boolean; otherExceptions: number },
): string | undefined {
  const names = f.records.length;
  const exceptions = f.rebind ? parseExceptions(f.rebindExceptions).sites.length + flags.otherExceptions : 0;
  const odd = [
    flags.invalid ? tx('dns', 'more.needsFix') : undefined,
    flags.uncovered ? tx('dns', 'more.uncovered') : undefined,
    f.intercept && !f.devices.own ? tx('dns', 'more.intercept') : undefined,
    blockDotOn(f) ? tx('dns', 'answer.blocksTheirDNSOverTLS') : undefined,
    f.rebind ? undefined : tx('dns', 'more.rebindOff'),
    exceptions === 0 ? undefined : tx('dns', 'more.rebindExceptions', { count: exceptions }),
    f.domain === 'lan' ? undefined : tx('dns', 'answer.domain', { domain: f.domain }),
    names === 0 ? undefined : tx('dns', 'answer.customNames', { count: names }),
  ].filter((x) => x !== undefined);
  return odd.length === 0 ? undefined : odd.join(' · ');
}
