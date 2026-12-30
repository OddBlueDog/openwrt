import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The VPN pages on Home: Send through a VPN (its tunnels, WireGuard and
// OpenVPN) and Remote access (its servers, a device each). Both read WireGuard's live state, only
// while they're on Home, every 10 s; Remote access reads its devices' names
// once.
import { dashboardQueries } from './queries';
import { useLive } from '@/lib/query/use-live';
import { useRead } from '@/lib/query/use-read';
import type { ReactElement } from 'react';
import { isConnected, splitEndpoint, type Tunnel, type WgInterface, type WgStatus } from '@/lib/api/wireguard';
import { formatBytes, formatDurationShort, formatNumber } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { tunnelLine } from '../vpn-client/model';
import { OVPN, SERVER } from '../remote-access/sections';
import type { VpnTunnel } from './reads';
import { cn } from '@/lib/utils';
import { quietNote, STATE_TONE, STATE_WORD, stateOf, type TunnelState, widgetRows } from './vpn-state';
import { EMPTY_GOES } from './fit';
import { Dot, OffNote, StateBadge, Way, Widget, WidgetLink } from './widget';

// one call for the VPN and Remote access widgets (and any repeat of either): they read the same status

function useTunnel(name: string): {
  iface: WgInterface | undefined;
  now: number;
  ready: boolean;
  failed: boolean;
  tunnel: Tunnel | null;
} {
  const { data, error } = useLive(dashboardQueries.tunnels());
  return {
    iface: data?.interfaces.find((i) => i.name === name),
    now: data?.now ?? 0,
    tunnel: data?.tunnel ?? null,
    ready: data !== undefined,
    failed: data === undefined && error !== undefined,
  };
}

const ago = (now: number, t: number): string =>
  t <= 0 ? tx('dashboard', 'vpn.never') : tx('dashboard', 'vpn.ago', { time: formatDurationShort(Math.max(0, now - t)) });

function Row({ label, children }: { label: string; children: ReactElement | string }): ReactElement {
  return (
    <div data-fit className="flex items-baseline justify-between gap-3">
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className="min-w-0 truncate text-right font-medium tabular">{children}</dd>
    </div>
  );
}

export function VpnCard(): ReactElement {
  const { data: status, error } = useLive(dashboardQueries.tunnels());
  const { data: tunnels } = useRead(dashboardQueries.vpnTunnels());
  const link = <WidgetLink to={pageLink('vpn-client')}>VPN</WidgetLink>;
  if (status === undefined || tunnels === undefined) {
    return (
      <Widget aside={error === undefined ? undefined : link}>
        <OffNote action={null}>{error === undefined ? tx('dashboard', 'vpn.loading') : tx('dashboard', 'vpn.error')}</OffNote>
      </Widget>
    );
  }
  const { shown, active } = widgetRows(tunnels.map((t) => ({ t, state: stateOf(status, t) })));
  if (active.length === 0) {
    return (
      <Widget
        aside={
          <StateBadge tone="off">
            {shown.length === 0 ? tx('dashboard', 'state.off') : tx('dashboard', 'vpnCards.notInUse')}
          </StateBadge>
        }
      >
        <OffNote action={<WidgetLink to={pageLink('vpn-client')}>{tx('dashboard', 'vpn.sendThrough')}</WidgetLink>}>
          {quietNote(tunnels.length, shown.length)}
        </OffNote>
      </Widget>
    );
  }
  const down = active.filter((r) => r.state === 'down').length;
  const badge =
    down === 0 ? (
      <StateBadge tone={active.some((r) => r.state === 'connecting') ? 'info' : 'success'}>
        {active.some((r) => r.state === 'connecting')
          ? tx('dashboard', 'vpnCards.connecting')
          : tx('dashboard', 'state.connected')}
      </StateBadge>
    ) : (
      <StateBadge tone="warning">
        {active.length === 1
          ? tx('dashboard', 'responsiveness.notAnswering')
          : tx('dashboard', 'vpnCards.notAnswering', { down: String(down) })}
      </StateBadge>
    );
  const aside = (
    <>
      {badge}
      {link}
    </>
  );
  const only = shown.length === 1 ? active[0] : undefined;
  if (only === undefined) {
    return (
      <Widget aside={aside}>
        <ul className="flex flex-1 flex-col gap-1.5 px-5 text-sm">
          {shown.map(({ t, state }) => (
            <li key={t.name} data-fit className="flex items-baseline justify-between gap-3">
              <span className="min-w-0 truncate">{t.label}</span>
              <span className="flex shrink-0 items-center gap-1.5 text-muted-foreground">
                <Dot tone={STATE_TONE[state]} className="self-center" />
                {STATE_WORD[state]}
              </span>
            </li>
          ))}
        </ul>
      </Widget>
    );
  }
  return <OneTunnel tunnel={only.t} state={only.state} status={status} aside={aside} />;
}

/** One tunnel on: where it connects, its last answer or since when it's up, and what went through it. */
function OneTunnel({
  tunnel,
  state,
  status,
  aside,
}: {
  tunnel: VpnTunnel;
  state: TunnelState;
  status: WgStatus;
  aside: ReactElement;
}): ReactElement {
  const s = status.tunnels[tunnel.name];
  const watch = s?.state ?? (tunnel.name === 'wg_out' ? status.tunnel : null);
  const peer = status.interfaces.find((i) => i.name === tunnel.name)?.peers[0];
  const kill = s?.killswitch ?? false;
  // a short form of the page's line: when it stopped answering, or that its DNS isn't
  const note = tunnelLine(watch, kill, (e) => new Date(e * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }));
  const server = peer !== undefined && peer.endpoint !== null ? splitEndpoint(peer.endpoint).host : tunnel.server;
  return (
    <Widget aside={aside}>
      <dl className="flex flex-1 flex-col gap-1.5 px-5 text-sm">
        {tunnel.label !== server && <Row label={tx('dashboard', 'vpnCards.tunnel')}>{tunnel.label}</Row>}
        <Row label={tx('dashboard', 'vpn.server')}>{server ?? tx('dashboard', 'vpn.notKnown')}</Row>
        {peer !== undefined ? (
          <Row label={tx('dashboard', 'vpn.lastAnswer')}>{ago(status.now, peer.latest_handshake)}</Row>
        ) : (
          state === 'up' &&
          watch !== null && (
            <Row label={tx('dashboard', 'system.upFor')}>{formatDurationShort(Math.max(0, status.now - watch.since))}</Row>
          )
        )}
        {note !== undefined && (
          <p data-fit className="text-muted-foreground">
            {note}
          </p>
        )}
        {/* what went through it since it came up, at the widget's foot */}
        {peer !== undefined && (
          <div data-fit className="mt-auto flex flex-wrap items-baseline justify-between gap-x-3 border-t pt-2">
            <dt className="text-muted-foreground">{tx('dashboard', 'vpn.through')}</dt>
            <dd className="ml-auto flex gap-3 font-medium whitespace-nowrap tabular">
              <span>
                <Way dir="down" /> {formatBytes(peer.rx_bytes)}
              </span>
              <span>
                <Way dir="up" /> {formatBytes(peer.tx_bytes)}
              </span>
            </dd>
          </div>
        )}
      </dl>
    </Widget>
  );
}

export function RemoteAccessCard(): ReactElement {
  const { iface, now, ready, failed } = useTunnel(SERVER);
  const { data: names } = useRead(dashboardQueries.peerNames());
  const ovpn = useRead(dashboardQueries.ovpnServer());
  const ovpnOn = ovpn.data?.on === true;
  // OpenVPN's state only while its server is on
  const ovpnLive = useLive({ ...dashboardQueries.ovpnStatus(), enabled: ovpnOn }).data;
  const link = <WidgetLink to={pageLink('remote-access')}>{tx('dashboard', 'widget.remote-access.title')}</WidgetLink>;
  if (!ready || ovpn.loading) {
    return (
      <Widget aside={failed ? link : undefined}>
        <OffNote action={null}>{failed ? tx('dashboard', 'remote.error') : tx('dashboard', 'remote.loading')}</OffNote>
      </Widget>
    );
  }
  if (iface === undefined && !ovpnOn) {
    return (
      <Widget aside={<StateBadge tone="off">{tx('dashboard', 'state.off')}</StateBadge>}>
        <OffNote action={<WidgetLink to={pageLink('remote-access')}>{tx('dashboard', 'remote.setUp')}</WidgetLink>}>
          {tx('dashboard', 'remote.intro')}
        </OffNote>
      </Widget>
    );
  }
  const clients = ovpnLive?.instances[OVPN]?.server?.clients ?? [];
  // both servers' devices: WireGuard's by their last handshake, OpenVPN's connected or not (its server says nothing of when)
  const devices = [
    ...(iface?.peers ?? []).map((p) => ({
      key: p.public_key,
      name: names?.get(p.public_key) ?? tx('dashboard', 'remote.aDevice'),
      up: isConnected(p, now),
      seen: p.latest_handshake,
    })),
    ...(ovpnOn ? (ovpn.data?.devices ?? []) : []).map((d) => {
      const c = clients.find((x) => x.name === d.section);
      return { key: d.section, name: d.name, up: c !== undefined, seen: c === undefined ? -1 : c.since };
    }),
  ];
  const connected = devices.filter((x) => x.up);
  // connected first, then the most recently seen
  const shown = [...devices].sort((a, b) => (a.up === b.up ? b.seen - a.seen : a.up ? -1 : 1));
  return (
    <Widget
      aside={
        <>
          <StateBadge tone="success">{tx('dashboard', 'state.on')}</StateBadge>
          {link}
        </>
      }
    >
      <div className="flex flex-col px-5">
        <span className="text-xs text-muted-foreground">{tx('dashboard', 'remote.connectedNow')}</span>
        <span className="text-3xl font-semibold tracking-tight tabular">
          {formatNumber(connected.length)}
          <span className="ml-1 text-base font-normal text-muted-foreground">
            <T ns="dashboard" k="internetDetailsCard.of" values={{ value: formatNumber(devices.length) }} />
          </span>
        </span>
      </div>
      {shown.length > 0 && (
        <ul className={cn('mt-auto flex flex-col gap-1 px-5 text-sm', EMPTY_GOES)} aria-label={tx('dashboard', 'remote.list')}>
          {shown.slice(0, 3).map(({ key, up, name, seen }) => (
            <li key={key} data-fit className="flex items-center justify-between gap-3">
              <span className="flex min-w-0 items-center gap-2">
                <Dot tone={up ? 'success' : 'off'} />
                <span className="truncate">{name}</span>
              </span>
              <span className="shrink-0 text-xs text-muted-foreground tabular">
                {up ? tx('dashboard', 'remote.connected') : seen < 0 ? tx('dashboard', 'vpnCards.notConnected') : ago(now, seen)}
              </span>
            </li>
          ))}
        </ul>
      )}
    </Widget>
  );
}
