import { tx } from '@/i18n/core';
// "What this sets up": the settings in words, a line each, and the very
// sections they're kept in. The words are the blocks' own (bricks/), the
// sections are those build.ts writes, so neither can say something else
// than a save does.
import { bool, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { bricks } from './bricks';
import { chosen } from './bricks/brick';
import { exitLabel } from './bricks/use-exit';
import { addedSince } from './by-hand';
import { type TailscaleData, wanted } from './build';
import type { TailscaleForm } from './model';

export interface Line {
  /** lets something through; false: keeps it out, or something to know */
  ok: boolean;
  text: string;
}

/**
 * The firewall's rules that keep something off the internet by naming the
 * internet's zone. What goes out through an exit node leaves by the
 * tailnet's zone, so they don't cover it.
 */
export function passedBy(form: TailscaleForm, data: TailscaleData): string[] {
  if (!form.enabled || !form.useExit) return [];
  const zones = chosen(form.exitNets, data).map((n) => n.zone);
  const covers = (s: Section): boolean => {
    const src = str(s, 'src');
    return zones.length > 0 && src !== undefined && (src === '*' || zones.includes(src));
  };
  return data.present.firewall
    .filter(
      (s) =>
        s['.type'] === 'rule' &&
        bool(s, 'enabled', true) &&
        ['REJECT', 'DROP'].includes(str(s, 'target') ?? '') &&
        str(s, 'dest') === data.wanZone &&
        covers(s),
    )
    .map((s) => str(s, 'name') ?? s['.name']);
}

/** What the settings set up, one line per part. */
export function describe(form: TailscaleForm, data: TailscaleData): Line[] {
  if (!form.enabled)
    return [
      {
        ok: false,
        text: tx('tailscale', 'summary.offNoPortIsOpenAndThe'),
      },
    ];
  const missed = passedBy(form, data);
  const added = data.setUp ? addedSince(data.present) : [];
  return [
    form.direct
      ? {
          ok: true,
          text: tx('tailscale', 'summary.opensUDPPortOnTheInternetSide', { port: form.port }),
        }
      : { ok: false, text: tx('tailscale', 'summary.noPortIsOpenOnTheInternet') },
    { ok: true, text: tx('tailscale', 'summary.addsAFirewallZoneForYourTailnet') },
    ...(added.length === 0
      ? []
      : [{ ok: true, text: tx('tailscale', 'summary.firewallRulesAddedElsewhereNameThatZone', { value: listText(added) }) }]),
    ...bricks.flatMap((b): Line[] => {
      if (form[b.key]) return [{ ok: true, text: b.adds(form, data) }];
      return b.without === undefined ? [] : [{ ok: false, text: b.without }];
    }),
    ...(missed.length === 0
      ? []
      : [
          {
            ok: false,
            text: tx('tailscale', 'summary.onlyYourOwnInternetConnectionNotWhatByCount', {
              value: listText(missed.map((n) => `“${n}”`)),
              count: missed.length,
              value3: exitLabel(form),
            }),
          },
        ]),
  ];
}

/** Where a kind of section is found in LuCI, in the order they're listed. */
const PLACES = [
  {
    get title(): string {
      return tx('tailscale', 'summary.firewallZone');
    },
    config: 'firewall',
    types: ['zone'],
  },
  {
    get title(): string {
      return tx('tailscale', 'summary.firewallForwardings');
    },
    config: 'firewall',
    types: ['forwarding'],
  },
  {
    get title(): string {
      return tx('tailscale', 'summary.firewallRules');
    },
    config: 'firewall',
    types: ['rule'],
  },
  {
    get title(): string {
      return tx('tailscale', 'summary.addressTranslationNAT');
    },
    config: 'firewall',
    types: ['nat'],
  },
  {
    get title(): string {
      return tx('tailscale', 'summary.routingRulesIPv4AndIPv6');
    },
    config: 'network',
    types: ['rule', 'rule6'],
  },
] as const;

export interface Written {
  title: string;
  /** the sections' names */
  names: string[];
}

/** The firewall and routing sections the settings are kept in, by kind: none while it's off. */
export function written(form: TailscaleForm, data: TailscaleData): Written[] {
  const sections = wanted(form, data);
  return PLACES.map(({ title, config, types }) => ({
    title,
    names: sections.filter((s) => s.config === config && (types as readonly string[]).includes(s.type)).map((s) => s.name),
  })).filter((w) => w.names.length > 0);
}
