// Network quality's settings form: what the probe measures and how often
// (milkflint.netquality), its checks and the UCI changes that save it.
import { z } from 'zod';
import type { Change } from '@/lib/api/uci';
import { ipv4Error, isIpv4, looksLikeIpv4, withoutLeadingZeros, writeWithoutZeros } from '@/lib/schemas';

export const pingTargets = [
  { value: '1.1.1.1', label: 'Cloudflare (1.1.1.1)' },
  { value: '8.8.8.8', label: 'Google (8.8.8.8)' },
  { value: '9.9.9.9', label: 'Quad9 (9.9.9.9)' },
] as const;

const HOST = /^[A-Za-z0-9.:-]+$/;
const HOST_MESSAGE = 'An IP address or host name.';
const DNS_SERVER_MESSAGE = 'An IPv4 address, with #port when it isn’t 53, e.g. 127.0.0.1#5354.';

/** A ping target: four numbers are an address (ping reads 192.168.1.010 as octal), anything else a name or an IPv6 address. */
function targetError(v: string): string | undefined {
  if (looksLikeIpv4(v)) return ipv4Error(v, HOST_MESSAGE);
  return HOST.test(v) ? undefined : HOST_MESSAGE;
}

/** The DNS server to time: an IPv4 address, #port optional (the probe's dns_path takes the same); '' for none. */
function dnsServerError(v: string): string | undefined {
  if (v === '') return undefined;
  const [address = '', port, extra] = v.split('#');
  if (extra !== undefined || (port !== undefined && !/^\d{1,5}$/.test(port))) return DNS_SERVER_MESSAGE;
  if (isIpv4(address)) return undefined;
  const plain = withoutLeadingZeros(address);
  return plain === undefined ? DNS_SERVER_MESSAGE : writeWithoutZeros(port === undefined ? plain : `${plain}#${port}`);
}

export const qualityFormSchema = z
  .object({
    enabled: z.boolean(),
    interval: z.string(),
    pingTarget: z.string(),
    customTarget: z.string(),
    dnsDomain: z.string().regex(/^[A-Za-z0-9.-]+\.[A-Za-z]{2,}$/, 'A domain name, e.g. openwrt.org.'),
    /** A DNS server to time instead of the ones devices use; '' for those. */
    dnsServer: z.string().superRefine((v, ctx) => {
      const message = dnsServerError(v);
      if (message !== undefined) ctx.addIssue({ code: 'custom', message });
    }),
    routes: z.boolean(),
  })
  .superRefine((f, ctx) => {
    const message = f.pingTarget === 'custom' ? targetError(f.customTarget) : undefined;
    if (message !== undefined) ctx.addIssue({ code: 'custom', path: ['customTarget'], message });
  });

export type QualityForm = z.infer<typeof qualityFormSchema>;

export function toChanges(f: QualityForm, saved: QualityForm): Change[] {
  return [
    {
      op: 'set',
      config: 'milkflint',
      section: 'netquality',
      values: {
        enabled: f.enabled ? '1' : '0',
        interval: f.interval,
        ping_target: f.pingTarget === 'custom' ? f.customTarget : f.pingTarget,
        dns_domain: f.dnsDomain,
        ...(f.dnsServer === '' ? {} : { dns_server: f.dnsServer }),
        routes: f.routes ? '1' : '0',
      },
    },
    ...(f.dnsServer === '' && saved.dnsServer !== ''
      ? [{ op: 'unset' as const, config: 'milkflint', section: 'netquality', options: ['dns_server'] }]
      : []),
  ];
}
