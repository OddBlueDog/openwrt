// Network -> Diagnostics router API (ubus object "milkflint.diagnostics",
// source/feed/milkflint-ui/files/features/diagnostics/rpcd.uc). Every reply is
// verified against a zod schema; an older firmware without the plugin returns
// null capabilities so the page shows a calm upgrade notice instead of failing.
import { z } from 'zod';
import {
  getDhcpLeases,
  getHostHints,
  getInterfaces,
  type HostHints,
  type Lease,
  type Lease6,
  type NetworkInterface,
} from '@/lib/api/network';
import { loadUplinks, type ResolvedUplinks } from '@/lib/api/uplinks';
import { call, UbusError, UbusStatus } from '@/lib/ubus';

export type AddressFamily = 'ipv4' | 'ipv6';

export const DNS_RECORD_TYPES = ['', 'A', 'AAAA', 'CNAME', 'MX', 'NS', 'PTR', 'SOA', 'SRV', 'TXT', 'ANY'] as const;
export type DnsRecordType = (typeof DNS_RECORD_TYPES)[number];

const capabilitiesSchema = z.object({
  tools: z.object({
    ping: z.boolean(),
    ping6: z.boolean(),
    traceroute: z.boolean(),
    traceroute6: z.boolean(),
    nslookup: z.boolean(),
    arp_scan: z.boolean(),
  }),
  defaults: z.object({
    ping: z.string(),
    route: z.string(),
    dns: z.string(),
  }),
});
export type DiagnosticsCapabilities = z.output<typeof capabilitiesSchema>;

const commandResultSchema = z.object({
  ok: z.boolean(),
  command: z.string(),
  code: z.number(),
  stdout: z.string(),
  stderr: z.string(),
  duration_ms: z.number(),
  timed_out: z.boolean(),
  error: z.string().optional(),
});
export type CommandResult = z.output<typeof commandResultSchema>;

const diagnosticNeighbourSchema = z.object({
  ip: z.string(),
  mac: z.string().nullable(),
  dev: z.string(),
  family: z.enum(['ipv4', 'ipv6']),
  state: z.number(),
});
export type DiagnosticNeighbour = z.output<typeof diagnosticNeighbourSchema>;

export interface DiagnosticsContext {
  /** null when talking to an older image without milkflint.diagnostics */
  capabilities: DiagnosticsCapabilities | null;
  interfaces: NetworkInterface[];
  uplinks: ResolvedUplinks;
  hints: HostHints;
  leases: { v4: Lease[]; v6: Lease6[] };
}

export function isDiagnosticsUnsupported(err: unknown): boolean {
  return (
    err instanceof UbusError &&
    (err.code === UbusStatus.methodNotFound || err.code === UbusStatus.notFound || err.code === UbusStatus.permissionDenied)
  );
}

export async function getCapabilities(): Promise<DiagnosticsCapabilities | null> {
  try {
    return await call('milkflint.diagnostics', 'capabilities', {}, capabilitiesSchema);
  } catch (err) {
    if (isDiagnosticsUnsupported(err)) return null;
    throw err;
  }
}

export async function loadDiagnosticsContext(): Promise<DiagnosticsContext> {
  const [capabilities, interfaces, hints, leases] = await Promise.all([
    getCapabilities(),
    getInterfaces().catch((): NetworkInterface[] => []),
    getHostHints().catch((): HostHints => ({})),
    getDhcpLeases().catch((): { v4: Lease[]; v6: Lease6[] } => ({ v4: [], v6: [] })),
  ]);
  const uplinks = await loadUplinks(interfaces);
  return { capabilities, interfaces, uplinks, hints, leases };
}

export interface PingRequest {
  host: string;
  family: AddressFamily;
  count: number;
  timeout: number;
  size?: number | undefined;
  device?: string | undefined;
}

export function runPing(req: PingRequest): Promise<CommandResult> {
  return call(
    'milkflint.diagnostics',
    'ping',
    {
      host: req.host,
      family: req.family,
      count: req.count,
      timeout: req.timeout,
      size: req.size ?? 0,
      device: req.device ?? '',
    },
    commandResultSchema,
  );
}

export interface TracerouteRequest {
  host: string;
  family: AddressFamily;
  maxHops: number;
  wait: number;
  resolve: boolean;
  device?: string | undefined;
}

export function runTraceroute(req: TracerouteRequest): Promise<CommandResult> {
  return call(
    'milkflint.diagnostics',
    'traceroute',
    {
      host: req.host,
      family: req.family,
      max_hops: req.maxHops,
      wait: req.wait,
      resolve: req.resolve,
      device: req.device ?? '',
    },
    commandResultSchema,
  );
}

export interface NslookupRequest {
  host: string;
  server?: string | undefined;
  recordType?: DnsRecordType | undefined;
}

export function runNslookup(req: NslookupRequest): Promise<CommandResult> {
  return call(
    'milkflint.diagnostics',
    'nslookup',
    {
      host: req.host,
      server: req.server ?? '',
      record_type: req.recordType ?? '',
    },
    commandResultSchema,
  );
}

export interface ArpScanRequest {
  device: string;
}

export function runArpScan(req: ArpScanRequest): Promise<CommandResult> {
  return call('milkflint.diagnostics', 'arp_scan', { device: req.device }, commandResultSchema);
}

export function getDiagnosticNeighbours(): Promise<DiagnosticNeighbour[]> {
  return call('milkflint.diagnostics', 'neighbours', {}, z.object({ neighbours: z.array(diagnosticNeighbourSchema) })).then(
    (r) => r.neighbours,
  );
}
