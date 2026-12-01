// Network -> Diagnostics: LuCI's Network -> Diagnostics tools (Ping, Traceroute,
// DNS lookup and ARP scan / Neighbours), built with live router context,
// structured parsed results alongside raw command output, and URL-synced tabs
// (#/diagnostics, #/diagnostics/traceroute, #/diagnostics/nslookup, #/diagnostics/neighbours).
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link, useNavigate } from '@tanstack/react-router';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useMemo } from 'react';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell } from '@/components/page-kit';
import { Badge } from '@/components/ui/badge';
import { Card } from '@/components/ui/card';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { ipv4, wanInterfaces, wanIpv6 } from '@/lib/api/network';
import { pageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { localScanDevices, quickTargets, sourceDevices } from './model';
import { NeighboursPanel } from './neighbours-panel';
import { NslookupPanel } from './nslookup-panel';
import { PingPanel } from './ping-panel';
import { diagnosticsQueries } from './queries';
import { TraceroutePanel } from './traceroute-panel';

const TITLE = 'Diagnostics';
const DESCRIPTION = 'Test reachability, trace routes, look up DNS records and inspect local neighbours from the router.';

type Tab = 'ping' | 'traceroute' | 'nslookup' | 'neighbours';

const TABS: readonly { id: Tab; label: string }[] = [
  { id: 'ping', label: 'Ping' },
  { id: 'traceroute', label: 'Traceroute' },
  { id: 'nslookup', label: 'DNS lookup' },
  { id: 'neighbours', label: 'Neighbours & ARP' },
];

function DiagnosticsBody(): ReactElement {
  const navigate = useNavigate();
  const tab = tabFrom(useSubPath(), TABS, 'ping');
  const { data: ctx } = useSuspenseQuery(diagnosticsQueries.context());

  const wan = useMemo(() => ctx.interfaces.find((i) => i.interface === 'wan'), [ctx.interfaces]);
  const wanV4 = ipv4(wan);
  const wanGw = wan?.route?.find((r) => r.target === '0.0.0.0' && r.mask === 0)?.nexthop;
  const v6 = useMemo(() => wanIpv6(wanInterfaces(ctx.interfaces)), [ctx.interfaces]);
  const hasIpv6 = v6.address !== undefined || v6.range !== undefined;
  const wanDns = useMemo(() => {
    const out: string[] = [];
    for (const iface of wanInterfaces(ctx.interfaces)) {
      for (const s of iface['dns-server'] ?? []) {
        if (!out.includes(s)) out.push(s);
      }
    }
    return out;
  }, [ctx.interfaces]);

  const devices = useMemo(() => sourceDevices(ctx.interfaces), [ctx.interfaces]);
  const scanDevices = useMemo(() => localScanDevices(ctx.interfaces), [ctx.interfaces]);
  const targets = useMemo(
    () => (ctx.capabilities === null ? [] : quickTargets(ctx.interfaces, ctx.capabilities.defaults, hasIpv6)),
    [ctx.interfaces, ctx.capabilities, hasIpv6],
  );

  if (ctx.capabilities === null) {
    return (
      <Card className="p-5">
        <Note tone="info" icon={<TriangleAlertIcon />}>
          This router’s firmware doesn’t include network diagnostics yet: it comes with a newer MilkFlint.{' '}
          <Link {...pageLink('upgrade')} className="font-medium link">
            Upgrade
          </Link>
        </Note>
      </Card>
    );
  }

  const capabilities = ctx.capabilities;
  const availableTools = [
    capabilities.tools.ping || capabilities.tools.ping6 ? 'Ping' : undefined,
    capabilities.tools.traceroute || capabilities.tools.traceroute6 ? 'Traceroute' : undefined,
    capabilities.tools.nslookup ? 'DNS lookup' : undefined,
    capabilities.tools.arp_scan ? 'ARP scan' : undefined,
  ].filter((t): t is string => t !== undefined);

  return (
    <div className="flex flex-col gap-4">
      <Answer columns={4} label="Network readiness">
        <AnswerCell
          title="IPv4 internet"
          value={<Badge variant={wan?.up === true ? 'success' : 'secondary'}>{wan?.up === true ? 'Up' : 'Down'}</Badge>}
        >
          {wanV4 !== undefined ? (
            <span className="font-mono text-xs">
              {wanV4}
              {wanGw !== undefined && wanGw !== '0.0.0.0' ? ` · gw ${wanGw}` : ''}
            </span>
          ) : (
            'No WAN IPv4 address'
          )}
        </AnswerCell>
        <AnswerCell
          title="IPv6 internet"
          value={<Badge variant={hasIpv6 ? 'success' : 'secondary'}>{hasIpv6 ? 'Available' : 'None'}</Badge>}
        >
          {v6.address !== undefined ? (
            <span className="font-mono text-xs break-all">{v6.address}</span>
          ) : v6.range !== undefined ? (
            <span className="font-mono text-xs break-all">Prefix {v6.range}</span>
          ) : (
            'No global IPv6 on WAN'
          )}
        </AnswerCell>
        <AnswerCell
          title="WAN DNS"
          value={
            <span className="text-sm font-medium">
              {wanDns.length === 0 ? 'Router default' : `${String(wanDns.length)} ${wanDns.length === 1 ? 'server' : 'servers'}`}
            </span>
          }
        >
          {wanDns.length > 0 ? (
            <span className="font-mono text-xs break-all">{wanDns.slice(0, 2).join(', ')}</span>
          ) : (
            'From local resolver'
          )}
        </AnswerCell>
        <AnswerCell title="Router tools" value={<Badge variant="info">{availableTools.length} ready</Badge>}>
          {availableTools.length === 0 ? 'None installed' : availableTools.join(' · ')}
        </AnswerCell>
      </Answer>

      <Tabs
        label="Diagnostic tools"
        prefix="diagnostics"
        items={TABS}
        value={tab}
        onChange={(nextTab) => {
          void navigate(tabLink('diagnostics', nextTab, 'ping'));
        }}
      />

      <TabPanel prefix="diagnostics" id="ping" value={tab}>
        <PingPanel capabilities={capabilities} targets={targets} devices={devices} />
      </TabPanel>

      <TabPanel prefix="diagnostics" id="traceroute" value={tab}>
        <TraceroutePanel capabilities={capabilities} targets={targets} devices={devices} />
      </TabPanel>

      <TabPanel prefix="diagnostics" id="nslookup" value={tab}>
        <NslookupPanel capabilities={capabilities} wanDnsServers={wanDns} />
      </TabPanel>

      <TabPanel prefix="diagnostics" id="neighbours" value={tab}>
        <NeighboursPanel
          active={tab === 'neighbours'}
          capabilities={capabilities}
          scanDevices={scanDevices}
          hints={ctx.hints}
          leases={ctx.leases}
        />
      </TabPanel>
    </div>
  );
}

export function DiagnosticsPage(): ReactElement {
  return (
    <>
      <PageHeader title={TITLE} description={DESCRIPTION} />
      <PageBoundary>
        <DiagnosticsBody />
      </PageBoundary>
    </>
  );
}
