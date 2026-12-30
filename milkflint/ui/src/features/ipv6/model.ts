import { tx } from '@/i18n/core';
// The IPv6 page's form: the mode (native, pass-through, off), how devices
// get addresses, and the local (ULA) prefix, with the UCI changes that save
// them.
import { z } from 'zod';
import { isIpv6 } from '@/lib/api/network';
import { sectionChanges, type Values } from '@/lib/api/owned';
import { type Change, type Section, list, str, bool } from '@/lib/api/uci';

export const modes = {
  native: {
    get label(): string {
      return tx('ipv6', 'mode.native.label');
    },
    get hint(): string {
      return tx('ipv6', 'mode.native.hint');
    },
  },
  relay: {
    get label(): string {
      return tx('ipv6', 'mode.relay.label');
    },
    get hint(): string {
      return tx('ipv6', 'mode.relay.hint');
    },
  },
  off: {
    get label(): string {
      return tx('ipv6', 'mode.off.label');
    },
    get hint(): string {
      return tx('ipv6', 'mode.off.hint');
    },
  },
} as const;
export type Mode = keyof typeof modes;

export const addressing = {
  slaac: {
    get label(): string {
      return tx('ipv6', 'addressing.slaac.label');
    },
    get hint(): string {
      return tx('ipv6', 'addressing.slaac.hint');
    },
  },
  both: {
    get label(): string {
      return tx('ipv6', 'addressing.both.label');
    },
    get hint(): string {
      return tx('ipv6', 'addressing.both.hint');
    },
  },
  dhcpv6: {
    get label(): string {
      return tx('ipv6', 'addressing.dhcpv6.label');
    },
    get hint(): string {
      return tx('ipv6', 'addressing.dhcpv6.hint');
    },
  },
} as const;
export type Addressing = keyof typeof addressing;

export const ipv6FormSchema = z
  .object({
    mode: z.enum(['native', 'relay', 'off']),
    addressing: z.enum(['slaac', 'both', 'dhcpv6']),
    ula: z.string(),
  })
  .refine(
    ({ mode, ula }) =>
      mode === 'off' ||
      ula === '' ||
      (/^f[cd][0-9a-f]{2}:[0-9a-f:]+\/(4[89]|5\d|6[0-4])$/i.test(ula) && isIpv6(ula.split('/')[0] ?? '')),
    { path: ['ula'], error: () => tx('ipv6', 'ula.error') },
  );

export type Ipv6Form = z.infer<typeof ipv6FormSchema>;

export interface Ipv6Data {
  form: Ipv6Form;
  wan: Section | undefined;
  wan6: Section | undefined;
  globals: Section | undefined;
  lan: Section | undefined;
  lanNetwork: Section | undefined;
  relay: Section | undefined;
  wanZone: Section | undefined;
}

export function toChanges(f: Ipv6Form, data: Ipv6Data): Change[] {
  const { form, globals, wan, wan6, wanZone, lan, lanNetwork, relay } = data;
  const changes: Change[] = [];
  const write = (config: string, type: string, name: string, s: Section | undefined, values: Values): void => {
    changes.push(...sectionChanges({ config, type, name: s?.['.name'] ?? name, values }, s));
  };
  if (f.mode !== 'off' && f.ula !== form.ula) write('network', 'globals', 'globals', globals, { ula_prefix: f.ula });
  // A prefix edit alone must not normalise a LuCI-managed DHCP/RA setup.
  if (f.mode === form.mode && (f.mode !== 'native' || f.addressing === form.addressing)) return changes;

  if (f.mode !== form.mode) {
    // The Internet page uses a separate DHCPv6 client on the PPP session.
    // Turning it back on also needs IPv6CP, unless wan6 uses another link.
    if (str(wan, 'proto') === 'pppoe' && (!wan6 || str(wan6, 'device') === '@wan') && (form.mode === 'off' || f.mode === 'off'))
      write('network', 'interface', 'wan', wan, { ipv6: f.mode === 'off' ? '0' : '1' });
    write(
      'network',
      'interface',
      'wan6',
      wan6,
      wan6 ? { disabled: f.mode === 'off' ? '1' : undefined } : { device: '@wan', proto: 'dhcpv6' },
    );
    const outside = list(wanZone, 'network');
    if (!wan6 && wanZone && !outside.includes('wan6'))
      write('firewall', 'zone', 'wan', wanZone, { network: [...outside, 'wan6'] });
  }
  if (f.mode === 'native' && lanNetwork && (str(lanNetwork, 'ip6assign') ?? '') === '')
    write('network', 'interface', 'lan', lanNetwork, { ip6assign: '64' });

  const relaying = { ra: 'relay', dhcpv6: 'relay', ndp: 'relay' };
  if (f.mode === 'relay') {
    write('dhcp', 'dhcp', 'wan6', relay, { ...relaying, interface: 'wan6', master: '1', ...(relay ? {} : { ignore: '1' }) });
  } else if (form.mode === 'relay' && relay && bool(relay, 'master')) {
    // The upstream pool can have its own settings from LuCI.
    const unset = ['master', ...Object.keys(relaying).filter((k) => str(relay, k) === 'relay')];
    changes.push({ op: 'unset', config: 'dhcp', section: relay['.name'], options: unset });
  }
  const native = {
    ra: 'server',
    dhcpv6: f.addressing === 'slaac' ? 'disabled' : 'server',
    ndp: 'disabled',
    ra_slaac: f.addressing === 'dhcpv6' ? '0' : '1',
    ra_flags: f.addressing === 'slaac' ? ['none'] : ['managed-config', 'other-config'],
  };
  const disabled = { ra: 'disabled', dhcpv6: 'disabled', ndp: 'disabled' };
  write('dhcp', 'dhcp', 'lan', lan, {
    ...(lan ? {} : { interface: 'lan', dhcpv4: 'disabled' }),
    ...(f.mode === 'native' ? native : f.mode === 'relay' ? relaying : disabled),
  });
  return changes;
}
