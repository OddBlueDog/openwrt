import { tx } from '@/i18n/core';
// Pure derivations, input validators and output parsers for Network -> Diagnostics.
// Kept apart from React so every parser (BusyBox ping/traceroute/nslookup,
// iputils variants, arp-scan, NUD neighbour states) is thoroughly unit-tested
// under node --test.
import { hintName, type HostHints, ipToInt, type Lease, type Lease6, type NetworkInterface } from '@/lib/api/network';
import { type ResolvedUplinks, resolveUplinks } from '@/lib/api/uplinks';
import { ipv4Error, isIpv4, isMac, looksLikeIpv4 } from '@/lib/schemas';
import { isWanPort } from '../multi-wan/sections';
import type { AddressFamily, DiagnosticNeighbour, DiagnosticsCapabilities, DnsRecordType } from './api';

export const ADDRESS_FAMILY_OPTIONS: readonly { value: AddressFamily; label: string }[] = [
  { value: 'ipv4', label: 'IPv4' },
  { value: 'ipv6', label: 'IPv6' },
];

export const DNS_RECORD_OPTIONS: readonly { value: DnsRecordType; label: string }[] = [
  {
    value: '',
    get label(): string {
      return tx('diagnostics', 'model.defaultAAAAA');
    },
  },
  {
    value: 'A',
    get label(): string {
      return tx('diagnostics', 'model.aIPv4Address');
    },
  },
  {
    value: 'AAAA',
    get label(): string {
      return tx('diagnostics', 'model.aAAAIPv6Address');
    },
  },
  {
    value: 'CNAME',
    get label(): string {
      return tx('diagnostics', 'model.cNAMEAlias');
    },
  },
  {
    value: 'MX',
    get label(): string {
      return tx('diagnostics', 'model.mXMailServer');
    },
  },
  {
    value: 'NS',
    get label(): string {
      return tx('diagnostics', 'model.nSNameServer');
    },
  },
  {
    value: 'TXT',
    get label(): string {
      return tx('diagnostics', 'model.tXTTextRecord');
    },
  },
  {
    value: 'PTR',
    get label(): string {
      return tx('diagnostics', 'model.pTRReverseLookup');
    },
  },
  {
    value: 'SOA',
    get label(): string {
      return tx('diagnostics', 'model.sOAStartOfAuthority');
    },
  },
  {
    value: 'SRV',
    get label(): string {
      return tx('diagnostics', 'model.sRVService');
    },
  },
  {
    value: 'ANY',
    get label(): string {
      return tx('diagnostics', 'model.aNYAllRecords');
    },
  },
];

export const PUBLIC_DNS_PRESETS: readonly { value: string; label: string }[] = [
  {
    value: '',
    get label(): string {
      return tx('diagnostics', 'model.routerDefault');
    },
  },
  {
    value: '1.1.1.1',
    get label(): string {
      return tx('diagnostics', 'model.1111Cloudflare');
    },
  },
  {
    value: '9.9.9.9',
    get label(): string {
      return tx('diagnostics', 'model.9999Quad9');
    },
  },
  {
    value: '8.8.8.8',
    get label(): string {
      return tx('diagnostics', 'model.8888Google');
    },
  },
];

export type NeighbourFamilyFilter = 'all' | 'ipv4' | 'ipv6';

export const NEIGHBOUR_FAMILY_OPTIONS: readonly { value: NeighbourFamilyFilter; label: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('diagnostics', 'model.all');
    },
  },
  {
    value: 'ipv4',
    get label(): string {
      return tx('diagnostics', 'model.iPv4ARP');
    },
  },
  {
    value: 'ipv6',
    get label(): string {
      return tx('diagnostics', 'model.iPv6NDP');
    },
  },
];

// ---- Input validation ----

export function isIpv4Literal(value: string): boolean {
  return ipToInt(value.trim()) !== undefined;
}

export function isIpv6Literal(value: string): boolean {
  const s = value.trim();
  return s.includes(':') && /^[0-9A-Fa-f:.]+$/.test(s) && /[0-9A-Fa-f]/.test(s);
}

/** Pick IPv6 when an IPv6 literal is entered (and supported), IPv4 for an IPv4 literal, else keep `current`. */
export function resolveAddressFamily(host: string, current: AddressFamily, hasIpv4: boolean, hasIpv6: boolean): AddressFamily {
  if (isIpv6Literal(host) && hasIpv6) return 'ipv6';
  if (isIpv4Literal(host) && hasIpv4) return 'ipv4';
  if (current === 'ipv4' && !hasIpv4 && hasIpv6) return 'ipv6';
  if (current === 'ipv6' && !hasIpv6 && hasIpv4) return 'ipv4';
  return current;
}

/**
 * Validate a hostname or IPv4/IPv6 target, matching the router's rpcd rules.
 * Returns a plain-English error message, or undefined when valid.
 */
export function validateHost(raw: string, allowUnderscore = false): string | undefined {
  const s = raw.trim();
  if (s === '') return tx('diagnostics', 'model.enterAHostnameOrIPAddress');
  if (s.length > 253) return tx('diagnostics', 'model.hostnamesMustBe253CharactersOrFewer');
  if (s.startsWith('-')) return tx('diagnostics', 'model.aHostnameOrAddressCannotStartWith');
  if (s.startsWith('.') || s.includes('..')) return tx('diagnostics', 'model.enterAValidHostnameWithoutEmptyLabels');
  if (s.includes(':')) {
    return isIpv6Literal(s) ? undefined : tx('diagnostics', 'model.enterAValidIPv6Address');
  }
  // four numbers are an address, never a name: ping would read 192.168.1.010 as octal, 192.168.1.8
  if (looksLikeIpv4(s)) return ipv4Error(s, tx('diagnostics', 'model.enterAValidIPv4Address'));
  const pattern = allowUnderscore ? /^[A-Za-z0-9_][A-Za-z0-9._-]*$/ : /^[A-Za-z0-9][A-Za-z0-9.-]*$/;
  return pattern.test(s) ? undefined : tx('diagnostics', 'model.useLettersNumbersDotsAndHyphensOnly');
}

/** Optional DNS server address (empty = router's default resolver). */
export function validateDnsServer(raw: string): string | undefined {
  const s = raw.trim();
  if (s === '') return undefined;
  const hostError = validateHost(s, false);
  if (hostError !== undefined) return hostError;
  if (!s.includes(':') && !s.includes('.')) return tx('diagnostics', 'model.enterAnIPAddressOrFullDomain');
  return undefined;
}

// ---- Network context helpers ----

export interface QuickTarget {
  label: string;
  host: string;
  family?: AddressFamily;
}

/** One-click targets built from the router's active WAN gateway, DNS servers and LuCI defaults. */
export function quickTargets(
  interfaces: readonly NetworkInterface[],
  defaults: DiagnosticsCapabilities['defaults'],
  hasIpv6: boolean,
  uplinks?: ResolvedUplinks,
): QuickTarget[] {
  const targets: QuickTarget[] = [];
  const seen = new Set<string>();
  const add = (label: string, host: string | undefined, family?: AddressFamily): void => {
    if (host === undefined) return;
    const trimmed = host.trim();
    if (trimmed === '' || seen.has(trimmed)) return;
    seen.add(trimmed);
    targets.push(family === undefined ? { label, host: trimmed } : { label, host: trimmed, family });
  };

  const resolved = uplinks ?? resolveUplinks(interfaces);
  const activeV4 = resolved.primaryV4;
  const wan = activeV4?.iface?.up === true ? activeV4.iface : undefined;
  const gw = activeV4?.iface?.up === true ? activeV4.gateway : undefined;
  if (gw !== undefined && gw !== '0.0.0.0') add(tx('diagnostics', 'model.wanGateway'), gw, 'ipv4');
  const firstDns = wan?.['dns-server']?.[0] ?? resolved.primaryV6?.iface?.['dns-server']?.[0];
  if (firstDns !== undefined) add(tx('diagnostics', 'model.wanDns'), firstDns, isIpv6Literal(firstDns) ? 'ipv6' : 'ipv4');

  add(defaults.ping, defaults.ping);
  add('1.1.1.1', '1.1.1.1', 'ipv4');
  if (hasIpv6) add('2606:4700:4700::1111', '2606:4700:4700::1111', 'ipv6');
  return targets;
}

export interface SourceDevice {
  /** Linux device name passed to -I / -i, e.g. "eth1" or "br-lan" */
  device: string;
  /** OpenWrt logical interface name, e.g. "wan" or "lan" */
  iface: string;
  /** Human-readable label shown in selects, e.g. "wan (eth1)" */
  label: string;
}

/** Live network devices that ping / traceroute can bind to as a source interface. */
export function sourceDevices(interfaces: readonly NetworkInterface[], uplinks?: ResolvedUplinks): SourceDevice[] {
  const byDev = new Map<string, SourceDevice>();
  const resolved = uplinks ?? resolveUplinks(interfaces);
  const primaryV4Name = resolved.primaryV4?.name;
  const primaryV6Name = resolved.primaryV6?.name;
  const wanOrder = [...resolved.ipv4.map((u) => u.name), ...resolved.ipv6.map((u) => u.name)];
  const priority = (iface: string): number => {
    if (iface === primaryV4Name) return 0;
    if (iface === primaryV6Name) return 1;
    if (wanOrder.includes(iface)) return 2;
    if (iface === 'wan') return 3;
    if (iface === 'wan6') return 4;
    if (iface === 'lan') return 5;
    return 6;
  };
  const sorted = [...interfaces]
    .filter((i) => i.up && i.interface !== 'loopback')
    .sort((a, b) => {
      const p = priority(a.interface) - priority(b.interface);
      return p !== 0 ? p : a.interface.localeCompare(b.interface);
    });
  for (const iface of sorted) {
    const device = iface.l3_device ?? iface.device;
    if (device === undefined || device === '' || device === 'lo' || byDev.has(device)) continue;
    byDev.set(device, {
      device,
      iface: iface.interface,
      label: iface.interface === device ? device : `${iface.interface} (${device})`,
    });
  }
  return [...byDev.values()];
}

/** Local devices preferred first for ARP scanning (LAN and guest bridges ahead of WANs). */
export function localScanDevices(interfaces: readonly NetworkInterface[], uplinks?: ResolvedUplinks): SourceDevice[] {
  const all = sourceDevices(interfaces, uplinks);
  const wanSet = new Set([...(uplinks?.ipv4.map((u) => u.name) ?? []), ...(uplinks?.ipv6.map((u) => u.name) ?? [])]);
  const isWan = (iface: string): boolean => iface.startsWith('wan') || isWanPort(iface) || wanSet.has(iface);
  const rank = (d: SourceDevice): number => (d.iface === 'lan' ? 0 : d.iface.startsWith('guest') ? 1 : isWan(d.iface) ? 3 : 2);
  return [...all].sort((a, b) => {
    const r = rank(a) - rank(b);
    return r !== 0 ? r : a.label.localeCompare(b.label);
  });
}

// ---- Ping parser ----

export interface PingReply {
  seq: number;
  bytes: number;
  from: string;
  ttl: number | undefined;
  timeMs: number;
}

export type PingStatus = 'reachable' | 'partial' | 'unreachable' | 'error';

export interface ParsedPing {
  resolvedIp: string | undefined;
  transmitted: number | undefined;
  received: number | undefined;
  lossPercent: number | undefined;
  rtt: { min: number; avg: number; max: number } | undefined;
  replies: PingReply[];
  status: PingStatus;
}

/** Parse BusyBox ping / ping6 and iputils-ping output into structured metrics. */
export function parsePingOutput(stdout: string, stderr: string, ok: boolean): ParsedPing {
  const lines = stdout.split(/\r?\n/);
  let resolvedIp: string | undefined;
  let transmitted: number | undefined;
  let received: number | undefined;
  let lossPercent: number | undefined;
  let rtt: { min: number; avg: number; max: number } | undefined;
  const replies: PingReply[] = [];

  for (const line of lines) {
    if (resolvedIp === undefined) {
      const hdr = /^PING\s+\S+\s+\(([^)]+)\)/i.exec(line);
      if (hdr?.[1] !== undefined) resolvedIp = hdr[1];
    }
    // 64 bytes from 1.1.1.1: seq=0 ttl=58 time=8.432 ms
    // 64 bytes from 1.1.1.1: icmp_seq=1 ttl=58 time=8.43 ms
    const reply =
      /^(\d+)\s+bytes\s+from\s+([^\s:]+)(?:\s+\([^)]+\))?:\s*(?:icmp_)?seq=(\d+)\s+(?:ttl|hlim)=(\d+)\s+time=([\d.]+)\s*ms/i.exec(
        line,
      );
    if (reply !== null) {
      replies.push({
        bytes: Number(reply[1]),
        from: reply[2] ?? '',
        seq: Number(reply[3]),
        ttl: Number(reply[4]),
        timeMs: Number(reply[5]),
      });
      continue;
    }
    // Some IPv6 BusyBox builds omit ttl/hlim
    const replyNoTtl = /^(\d+)\s+bytes\s+from\s+([^\s:]+)(?:\s+\([^)]+\))?:\s*(?:icmp_)?seq=(\d+)\s+time=([\d.]+)\s*ms/i.exec(
      line,
    );
    if (replyNoTtl !== null) {
      replies.push({
        bytes: Number(replyNoTtl[1]),
        from: replyNoTtl[2] ?? '',
        seq: Number(replyNoTtl[3]),
        ttl: undefined,
        timeMs: Number(replyNoTtl[4]),
      });
      continue;
    }
    const stats =
      /(\d+)\s+packets?\s+transmitted,\s+(\d+)\s+(?:packets?\s+)?received(?:,\s+\+?\d+\s+\w+)*,\s+([\d.]+)%\s+packet\s+loss/i.exec(
        line,
      );
    if (stats !== null) {
      transmitted = Number(stats[1]);
      received = Number(stats[2]);
      lossPercent = Number(stats[3]);
      continue;
    }
    const rttMatch = /(?:round-trip|rtt)\s+min\/avg\/max(?:\/mdev)?\s*=\s*([\d.]+)\/([\d.]+)\/([\d.]+)(?:\/[\d.]+)?\s*ms/i.exec(
      line,
    );
    if (rttMatch !== null) {
      rtt = {
        min: Number(rttMatch[1]),
        avg: Number(rttMatch[2]),
        max: Number(rttMatch[3]),
      };
    }
  }

  let status: PingStatus;
  if (transmitted !== undefined && received !== undefined) {
    if (received === 0) status = 'unreachable';
    else if (received < transmitted) status = 'partial';
    else status = 'reachable';
  } else if (replies.length > 0 && ok) {
    status = 'reachable';
  } else if (stderr.trim() !== '' || !ok) {
    status = 'error';
  } else {
    status = 'unreachable';
  }

  return { resolvedIp, transmitted, received, lossPercent, rtt, replies, status };
}

// ---- Traceroute parser ----

export interface TracerouteHop {
  hop: number;
  host: string | undefined;
  ip: string | undefined;
  rttsMs: number[];
  timedOut: boolean;
  annotation: string | undefined;
  raw: string;
}

export interface ParsedTraceroute {
  targetIp: string | undefined;
  maxHops: number | undefined;
  hops: TracerouteHop[];
  reached: boolean;
  respondedCount: number;
}

/** Parse BusyBox traceroute / traceroute6 output into a hop-by-hop list. */
export function parseTracerouteOutput(stdout: string, stderr: string): ParsedTraceroute {
  const combined = `${stdout}\n${stderr}`.split(/\r?\n/);
  let targetIp: string | undefined;
  let maxHops: number | undefined;
  const hops: TracerouteHop[] = [];

  for (const line of combined) {
    if (targetIp === undefined) {
      const hdr = /^traceroute\s+to\s+\S+\s+\(([^)]+)\)(?:,\s+(\d+)\s+hops?\s+max)?/i.exec(line.trim());
      if (hdr?.[1] !== undefined) {
        targetIp = hdr[1];
        if (hdr[2] !== undefined) maxHops = Number(hdr[2]);
        continue;
      }
    }
    const hopMatch = /^\s*(\d{1,2})\s+(.+)$/.exec(line);
    if (hopMatch === null) continue;
    const hop = Number(hopMatch[1]);
    const body = (hopMatch[2] ?? '').trim();
    if (/^(?:\*\s*)+$/.test(body)) {
      hops.push({ hop, host: undefined, ip: undefined, rttsMs: [], timedOut: true, annotation: undefined, raw: body });
      continue;
    }

    const rttsMs: number[] = [];
    for (const m of body.matchAll(/([\d.]+)\s*ms/g)) {
      const v = Number(m[1]);
      if (Number.isFinite(v)) rttsMs.push(v);
    }

    const ann = /(!\S+)/.exec(body)?.[1];
    // Named hop: "router.isp.net (203.0.113.1)  4.210 ms"
    const named = /^([^\s*]+)\s+\(([^)]+)\)/.exec(body);
    let host: string | undefined;
    let ip: string | undefined;
    if (named !== null) {
      const candidateHost = named[1];
      const candidateIp = named[2];
      if (candidateHost !== undefined && candidateHost !== candidateIp) host = candidateHost;
      ip = candidateIp;
    } else {
      const firstToken = /^([^\s*]+)/.exec(body)?.[1];
      if (firstToken !== undefined) {
        if (isIpv4Literal(firstToken) || isIpv6Literal(firstToken)) ip = firstToken;
        else host = firstToken;
      }
    }

    hops.push({
      hop,
      host,
      ip,
      rttsMs,
      timedOut: rttsMs.length === 0 && ip === undefined && host === undefined,
      annotation: ann,
      raw: body,
    });
  }

  const respondedCount = hops.filter((h) => !h.timedOut).length;
  const lastResponded = [...hops].reverse().find((h) => !h.timedOut);
  const reached = targetIp !== undefined && lastResponded?.ip?.toLowerCase() === targetIp.toLowerCase();

  return { targetIp, maxHops, hops, reached, respondedCount };
}

// ---- Nslookup parser ----

export interface DnsRecord {
  type: string;
  name: string | undefined;
  value: string;
}

export interface ParsedNslookup {
  server: string | undefined;
  canonicalName: string | undefined;
  records: DnsRecord[];
  errorHint: string | undefined;
}

/** Parse BusyBox / BIND nslookup output into server info, records and error codes. */
export function parseNslookupOutput(stdout: string, stderr: string): ParsedNslookup {
  const lines = stdout.split(/\r?\n/);
  let server: string | undefined;
  let canonicalName: string | undefined;
  let inHeader = true;
  let currentName: string | undefined;
  const records: DnsRecord[] = [];
  const seen = new Set<string>();

  const pushRecord = (type: string, name: string | undefined, value: string): void => {
    const cleaned = value.trim();
    if (cleaned === '') return;
    const key = `${type}|${name ?? ''}|${cleaned}`;
    if (seen.has(key)) return;
    seen.add(key);
    records.push({ type, name, value: cleaned });
  };

  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (line === '') {
      if (server !== undefined) inHeader = false;
      continue;
    }
    if (line.startsWith('Non-authoritative answer:') || line.startsWith('Authoritative answers can be found')) {
      inHeader = false;
      continue;
    }
    const srvMatch = /^Server:\s*(.+)$/i.exec(line);
    if (srvMatch?.[1] !== undefined) {
      server = srvMatch[1].trim();
      continue;
    }
    if (inHeader) {
      const hdrAddr = /^Address(?:\s+\d+)?:\s*(.+)$/i.exec(line);
      if (hdrAddr?.[1] !== undefined) {
        // Server block's own address line: keep the server label and leave header on next line
        server ??= hdrAddr[1].trim();
        continue;
      }
      // If we hit Name: or a record line without a blank separator, the header ended
      inHeader = false;
    }

    const nameMatch = /^Name:\s*(.+)$/i.exec(line);
    if (nameMatch?.[1] !== undefined) {
      currentName = nameMatch[1].trim();
      continue;
    }
    // BusyBox & BIND address lines: "Address: 1.2.3.4", "Address 1: 1.2.3.4 host"
    const addrMatch = /^Address(?:\s+\d+)?:\s*(\S+)(?:\s+(.+))?$/i.exec(line);
    if (addrMatch?.[1] !== undefined) {
      const addr = addrMatch[1];
      const trailing = addrMatch[2]?.trim();
      const recType = isIpv6Literal(addr) ? 'AAAA' : isIpv4Literal(addr) ? 'A' : 'ADDR';
      pushRecord(recType, currentName, trailing !== undefined && trailing !== '' ? `${addr} (${trailing})` : addr);
      continue;
    }
    const cnameMatch = /^(\S+)\s+canonical name\s*=\s*(.+)$/i.exec(line);
    if (cnameMatch?.[2] !== undefined) {
      canonicalName = cnameMatch[2].trim();
      pushRecord('CNAME', cnameMatch[1], canonicalName);
      continue;
    }
    const mxMatch = /^(\S+)\s+mail exchanger\s*=\s*(.+)$/i.exec(line);
    if (mxMatch?.[2] !== undefined) {
      pushRecord('MX', mxMatch[1], mxMatch[2]);
      continue;
    }
    const nsMatch = /^(\S+)\s+nameserver\s*=\s*(.+)$/i.exec(line);
    if (nsMatch?.[2] !== undefined) {
      pushRecord('NS', nsMatch[1], nsMatch[2]);
      continue;
    }
    const txtMatch = /^(\S+)\s+text\s*=\s*(.+)$/i.exec(line);
    if (txtMatch?.[2] !== undefined) {
      pushRecord('TXT', txtMatch[1], txtMatch[2]);
      continue;
    }
    const ptrMatch = /^(\S+)\s+name\s*=\s*(.+)$/i.exec(line);
    if (ptrMatch?.[2] !== undefined) {
      pushRecord('PTR', ptrMatch[1], ptrMatch[2]);
      continue;
    }
    const srvRecMatch = /^(\S+)\s+service\s*=\s*(.+)$/i.exec(line);
    if (srvRecMatch?.[2] !== undefined) {
      pushRecord('SRV', srvRecMatch[1], srvRecMatch[2]);
      continue;
    }
    const soaMatch = /^(origin|mail addr|serial|refresh|retry|expire|minimum)\s*=\s*(.+)$/i.exec(line);
    if (soaMatch?.[1] !== undefined && soaMatch[2] !== undefined) {
      pushRecord('SOA', soaMatch[1], soaMatch[2]);
    }
  }

  const allText = `${stdout}\n${stderr}`;
  let errorHint: string | undefined;
  if (/NXDOMAIN/i.test(allText)) errorHint = tx('diagnostics', 'model.nXDOMAINDomainNameDoesNotExist');
  else if (/SERVFAIL/i.test(allText)) errorHint = tx('diagnostics', 'model.sERVFAILDNSServerFailedToAnswer');
  else if (/REFUSED/i.test(allText)) errorHint = tx('diagnostics', 'model.rEFUSEDDNSServerRefusedTheQuery');
  else if (/timed out|no servers could be reached/i.test(allText))
    errorHint = tx('diagnostics', 'model.dNSServerDidNotRespondInTime');
  else if (/can't resolve|No answer/i.test(allText) && records.length === 0)
    errorHint = tx('diagnostics', 'model.noDNSRecordsFound');

  return { server, canonicalName, records, errorHint };
}

// ---- ARP scan parser ----

export interface ArpScanHost {
  ip: string;
  mac: string;
  vendor: string | undefined;
  replies: number;
  rttMs?: number;
  vlan?: number;
  sharedIp?: boolean;
}

/** Keep each responding MAC, even if another one answers for the same IP.
 * Count the actual replies per pair. arp-scan's DUP counter is per IP. */
export function parseArpScanOutput(stdout: string): ArpScanHost[] {
  const hosts = new Map<string, ArpScanHost>();
  const first = new Map<string, ArpScanHost>();
  for (const line of stdout.split(/\r?\n/)) {
    const [ip, hardware, ...fields] = line.split('\t');
    // A different Ethernet source is appended in parentheses.
    const mac = hardware?.split(' ')[0]?.toLowerCase();
    if (ip === undefined || !isIpv4(ip) || mac === undefined || !isMac(mac)) continue;
    const key = `${ip}|${mac}`;
    const seen = hosts.get(key);
    if (seen) {
      seen.replies++;
      continue;
    }
    const timing = /^RTT=(\d+(?:\.\d+)?) ms$/.exec(fields.at(-1) ?? '');
    if (timing) fields.pop();
    // arp-scan appends framing and protocol details to the vendor field.
    const details = (fields[0] ?? '')
      .trim()
      .replace(/ \(DUP: \d+\)$/, '')
      .replace(/ \(ARP Proto=0x[\da-f]{4}\)$/i, '');
    const vlan = / \(802\.1Q VLAN=(\d+)\)$/.exec(details);
    const name = details.slice(0, vlan?.index).replace(/ \(802\.2 LLC\/SNAP\)$/, '');
    const vendor = name !== '' && !/^\(Unknown(?:: locally administered)?\)$/i.test(name) ? name : undefined;
    const host: ArpScanHost = { ip, mac, vendor, replies: 1 };
    if (timing && Number.isFinite(Number(timing[1]))) host.rttMs = Number(timing[1]);
    if (vlan) host.vlan = Number(vlan[1]);
    const other = first.get(ip);
    if (other) {
      other.sharedIp = true;
      host.sharedIp = true;
    } else first.set(ip, host);
    hosts.set(key, host);
  }
  return [...hosts.values()];
}

// ---- Kernel neighbour table (ARP & IPv6 NDP) ----

const NUD_INCOMPLETE = 0x01;
const NUD_REACHABLE = 0x02;
const NUD_STALE = 0x04;
const NUD_DELAY = 0x08;
const NUD_PROBE = 0x10;
const NUD_FAILED = 0x20;
const NUD_NOARP = 0x40;
const NUD_PERMANENT = 0x80;

export interface NeighbourStateInfo {
  label: string;
  tone: 'success' | 'warning' | 'destructive' | 'secondary';
  rank: number;
}

/** Decode Linux netlink NUD_* state bitmask into a human label and badge tone. */
export function neighbourStateInfo(state: number): NeighbourStateInfo {
  if ((state & NUD_REACHABLE) !== 0) return { label: tx('diagnostics', 'model.reachable'), tone: 'success', rank: 0 };
  if ((state & NUD_PERMANENT) !== 0) return { label: tx('diagnostics', 'model.permanent'), tone: 'success', rank: 1 };
  if ((state & NUD_DELAY) !== 0) return { label: tx('diagnostics', 'model.delay'), tone: 'warning', rank: 2 };
  if ((state & NUD_PROBE) !== 0) return { label: tx('diagnostics', 'model.probing'), tone: 'warning', rank: 3 };
  if ((state & NUD_STALE) !== 0) return { label: tx('diagnostics', 'model.stale'), tone: 'secondary', rank: 4 };
  if ((state & NUD_INCOMPLETE) !== 0) return { label: tx('diagnostics', 'model.incomplete'), tone: 'warning', rank: 5 };
  if ((state & NUD_FAILED) !== 0) return { label: tx('diagnostics', 'model.failed'), tone: 'destructive', rank: 6 };
  if ((state & NUD_NOARP) !== 0) return { label: tx('diagnostics', 'model.noARP'), tone: 'secondary', rank: 7 };
  return { label: tx('diagnostics', 'model.unknown'), tone: 'secondary', rank: 8 };
}

export interface NeighbourRow {
  key: string;
  ip: string;
  mac: string | undefined;
  dev: string;
  family: AddressFamily;
  state: number;
  stateInfo: NeighbourStateInfo;
  vendor?: string | undefined;
  hostname: string | undefined;
}

/** Attach known hostnames from host hints and DHCP leases to kernel ARP/NDP entries. */
export function enrichNeighbours(
  list: readonly DiagnosticNeighbour[],
  hints: HostHints,
  leases: { v4: readonly Lease[]; v6: readonly Lease6[] },
): NeighbourRow[] {
  const byMac = new Map<string, string>();
  const byIp = new Map<string, string>();
  for (const [mac, hint] of Object.entries(hints)) {
    const name = hintName(hint);
    if (name === undefined) continue;
    byMac.set(mac.toLowerCase(), name);
    for (const ip of hint.ipaddrs ?? []) byIp.set(ip.toLowerCase(), name);
    for (const ip of hint.ip6addrs ?? []) byIp.set(ip.toLowerCase(), name);
  }
  for (const l of leases.v4) {
    if (l.hostname === undefined || l.hostname === '') continue;
    byMac.set(l.macaddr.toLowerCase(), l.hostname);
    if (l.ipaddr !== undefined) byIp.set(l.ipaddr.toLowerCase(), l.hostname);
  }
  for (const l of leases.v6) {
    if (l.hostname === undefined || l.hostname === '') continue;
    if (l.macaddr !== undefined) byMac.set(l.macaddr.toLowerCase(), l.hostname);
    for (const ip of l.ip6addrs) byIp.set(ip.toLowerCase(), l.hostname);
  }

  return list
    .map((n): NeighbourRow => {
      const mac = n.mac === null ? undefined : n.mac.toLowerCase();
      const hostname = (mac === undefined ? undefined : byMac.get(mac)) ?? byIp.get(n.ip.toLowerCase());
      return {
        key: `${n.dev}|${n.ip}`,
        ip: n.ip,
        mac,
        dev: n.dev,
        family: n.family,
        state: n.state,
        stateInfo: neighbourStateInfo(n.state),
        hostname,
      };
    })
    .sort((a, b) => {
      const rank = a.stateInfo.rank - b.stateInfo.rank;
      if (rank !== 0) return rank;
      const dev = a.dev.localeCompare(b.dev);
      return dev !== 0 ? dev : a.ip.localeCompare(b.ip, 'en', { numeric: true });
    });
}

export function filterNeighbours(
  rows: readonly NeighbourRow[],
  family: NeighbourFamilyFilter,
  device: string,
  query: string,
): NeighbourRow[] {
  const q = query.trim().toLowerCase();
  return rows.filter(
    (r) =>
      (family === 'all' || r.family === family) &&
      (device === '' || r.dev === device) &&
      (q === '' ||
        r.ip.toLowerCase().includes(q) ||
        (r.mac?.includes(q) ?? false) ||
        (r.hostname?.toLowerCase().includes(q) ?? false) ||
        (r.vendor?.toLowerCase().includes(q) ?? false) ||
        r.dev.toLowerCase().includes(q) ||
        r.stateInfo.label.toLowerCase().includes(q)),
  );
}
