import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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
import { ipv4, wanIpv6 } from '@/lib/api/network';
import { pageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { localScanDevices, quickTargets, sourceDevices } from './model';
import { NeighboursPanel } from './neighbours-panel';
import { NslookupPanel } from './nslookup-panel';
import { PingPanel } from './ping-panel';
import { diagnosticsQueries } from './queries';
import { TraceroutePanel } from './traceroute-panel';

const titleText = (): string => tx('diagnostics', 'page.diagnostics');
const descriptionText = (): string => tx('diagnostics', 'page.testReachabilityTraceRoutesLookUpDNS');

type Tab = 'ping' | 'traceroute' | 'nslookup' | 'neighbours';

const TABS: readonly { id: Tab; label: string }[] = [
  {
    id: 'ping',
    get label(): string {
      return tx('diagnostics', 'page.ping');
    },
  },
  {
    id: 'traceroute',
    get label(): string {
      return tx('diagnostics', 'page.traceroute');
    },
  },
  {
    id: 'nslookup',
    get label(): string {
      return tx('diagnostics', 'nslookupPanel.dNSLookup');
    },
  },
  {
    id: 'neighbours',
    get label(): string {
      return tx('diagnostics', 'page.neighboursARP');
    },
  },
];

function DiagnosticsBody(): ReactElement {
  const navigate = useNavigate();
  const tab = tabFrom(useSubPath(), TABS, 'ping');
  const { data: ctx } = useSuspenseQuery(diagnosticsQueries.context());

  const wan = ctx.uplinks.primaryV4?.iface;
  const wanV4 = ipv4(wan);
  const wanGw = ctx.uplinks.primaryV4?.gateway;
  const v6 = useMemo(() => wanIpv6(ctx.uplinks.interfaces), [ctx.uplinks]);
  const hasIpv6 = v6.address !== undefined || v6.range !== undefined;
  const wanDns = useMemo(() => {
    const out: string[] = [];
    for (const iface of ctx.uplinks.interfaces) {
      for (const s of iface['dns-server'] ?? []) {
        if (!out.includes(s)) out.push(s);
      }
    }
    return out;
  }, [ctx.uplinks]);

  const devices = useMemo(() => sourceDevices(ctx.interfaces, ctx.uplinks), [ctx.interfaces, ctx.uplinks]);
  const scanDevices = useMemo(() => localScanDevices(ctx.interfaces, ctx.uplinks), [ctx.interfaces, ctx.uplinks]);
  const targets = useMemo(
    () => (ctx.capabilities === null ? [] : quickTargets(ctx.interfaces, ctx.capabilities.defaults, hasIpv6, ctx.uplinks)),
    [ctx.interfaces, ctx.capabilities, hasIpv6, ctx.uplinks],
  );

  if (ctx.capabilities === null) {
    return (
      <Card className="p-5">
        <Note tone="info" icon={<TriangleAlertIcon />}>
          {tx('diagnostics', 'page.thisRoutersFirmwareDoesntIncludeNetworkDiagnostics')}{' '}
          <Link {...pageLink('upgrade')} className="font-medium link">
            {tx('diagnostics', 'page.upgrade')}
          </Link>
        </Note>
      </Card>
    );
  }

  const capabilities = ctx.capabilities;
  const availableTools = [
    capabilities.tools.ping || capabilities.tools.ping6 ? tx('diagnostics', 'page.ping') : undefined,
    capabilities.tools.traceroute || capabilities.tools.traceroute6 ? tx('diagnostics', 'page.traceroute') : undefined,
    capabilities.tools.nslookup ? tx('diagnostics', 'nslookupPanel.dNSLookup') : undefined,
    capabilities.tools.arp_scan ? tx('diagnostics', 'neighboursPanel.aRPScan') : undefined,
  ].filter((t): t is string => t !== undefined);

  return (
    <div className="flex flex-col gap-4">
      <Answer columns={4} label={tx('diagnostics', 'page.networkReadiness')}>
        <AnswerCell
          title={tx('diagnostics', 'page.iPv4Internet')}
          value={
            <Badge variant={wan?.up === true ? 'success' : 'secondary'}>
              {wan?.up === true ? tx('diagnostics', 'page.up') : tx('diagnostics', 'page.down')}
            </Badge>
          }
        >
          {wanV4 !== undefined ? (
            <span className="font-mono text-xs">
              {wanV4}
              {wanGw !== undefined && wanGw !== '0.0.0.0' ? tx('diagnostics', 'page.gw', { wanGw }) : ''}
            </span>
          ) : (
            tx('diagnostics', 'page.noWANIPv4Address')
          )}
        </AnswerCell>
        <AnswerCell
          title={tx('diagnostics', 'page.iPv6Internet')}
          value={
            <Badge variant={hasIpv6 ? 'success' : 'secondary'}>
              {hasIpv6 ? tx('diagnostics', 'page.available') : tx('diagnostics', 'page.none')}
            </Badge>
          }
        >
          {v6.address !== undefined ? (
            <span className="font-mono text-xs break-all">{v6.address}</span>
          ) : v6.range !== undefined ? (
            <span className="font-mono text-xs break-all">
              <T ns="diagnostics" k="page.prefix" values={{ range: v6.range }} />
            </span>
          ) : (
            tx('diagnostics', 'page.noGlobalIPv6OnWAN')
          )}
        </AnswerCell>
        <AnswerCell
          title={tx('diagnostics', 'page.wANDNS')}
          value={
            <span className="text-sm font-medium">
              {wanDns.length === 0
                ? tx('diagnostics', 'model.routerDefault')
                : tx('diagnostics', 'page.serverCount', { count: wanDns.length })}
            </span>
          }
        >
          {wanDns.length > 0 ? (
            <span className="font-mono text-xs break-all">{wanDns.slice(0, 2).join(', ')}</span>
          ) : (
            tx('diagnostics', 'page.fromLocalResolver')
          )}
        </AnswerCell>
        <AnswerCell
          title={tx('diagnostics', 'page.routerTools')}
          value={
            <Badge variant="info">
              <T ns="diagnostics" k="page.ready" values={{ length: availableTools.length }} />
            </Badge>
          }
        >
          {availableTools.length === 0 ? tx('diagnostics', 'page.noneInstalled') : availableTools.join(' · ')}
        </AnswerCell>
      </Answer>

      <Tabs
        label={tx('diagnostics', 'page.diagnosticTools')}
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
      <PageHeader title={titleText()} description={descriptionText()} />
      <PageBoundary>
        <DiagnosticsBody />
      </PageBoundary>
    </>
  );
}
