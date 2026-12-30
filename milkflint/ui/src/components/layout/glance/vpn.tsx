import { Link } from '@tanstack/react-router';
import { ChevronRightIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { dashboardQueries } from '@/features/dashboard/queries';
import { tailscaleQueries } from '@/features/tailscale/queries';
import { useLive } from '@/lib/query/use-live';
import { useRead } from '@/lib/query/use-read';
import { pageLink } from '@/lib/router';
import { tx, useT } from '@/i18n';
import { cn } from '@/lib/utils';
import { type Overview, vpnDetails, vpnFault, type VpnRow, vpnWord } from './model';
import { DeviceEntry, Fact } from './pane';

const pages = ['vpn-client', 'tailscale', 'remote-access'] as const;
const protocol = { amneziawg: 'AmneziaWG', wireguard: 'WireGuard', openvpn: 'OpenVPN', tailscale: 'Tailscale' };
/** A tailnet can have hundreds: its own page lists them all. */
const DEVICES = 8;

/** The VPNs in use, each with its state, where it connects and who's on it. */
export function Vpns({ summary, navigate }: { summary: Overview; navigate: () => void }): ReactElement {
  const t = useT('shell');
  const { vpns } = summary;
  const has = (test: (row: VpnRow) => boolean): boolean => vpns.some(test);
  const wireguard = has((r) => r.page === 'remote-access' && r.kind !== 'openvpn');
  const openvpn = has((r) => r.page === 'remote-access' && r.kind === 'openvpn');
  // the summary's own readings: nothing is asked for twice, nor for a VPN that's off
  const read = {
    wg: useLive({ ...dashboardQueries.tunnels(), enabled: wireguard || has((r) => r.page === 'vpn-client') }).data,
    ovpn: useLive({ ...dashboardQueries.ovpnStatus(), enabled: openvpn }).data,
    ts: useRead({ ...tailscaleQueries.status(), enabled: has((r) => r.kind === 'tailscale') }).data,
    tunnels: useRead({ ...dashboardQueries.vpnTunnels(), enabled: has((r) => r.page === 'vpn-client') }).data,
    peerNames: useRead({ ...dashboardQueries.peerNames(), enabled: wireguard }).data,
    ovpnServer: useRead({ ...dashboardQueries.ovpnServer(), enabled: openvpn }).data,
  };
  return (
    <div className="mf-glance-scroll grid content-start gap-4 px-4 pb-4" data-slot="glance-vpns">
      {summary.vpnUnknown && (
        <p role="status" className="text-sm text-muted-foreground">
          {tx('dashboard', 'vpn.error')}
        </p>
      )}
      {pages.map((page) => {
        const rows = vpns.filter((r) => r.page === page);
        const title = tx('menu', `page.${page}.title`);
        return (
          <section key={page} aria-label={title}>
            <Link
              {...pageLink(page)}
              onClick={navigate}
              className="group flex min-h-9 items-center justify-between gap-2 border-b text-sm font-semibold pointer-coarse:min-h-11"
            >
              <h3>{title}</h3>
              <span className="flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground group-hover:text-foreground group-hover:underline">
                {rows.length === 0 && !summary.vpnUnknown ? tx('dashboard', 'state.off') : t('glance.more')}
                <ChevronRightIcon aria-hidden className="size-3.5" />
              </span>
            </Link>
            {rows.map((row) => {
              const tunnel = read.tunnels?.find((x) => x.name === row.id);
              const kind = protocol[row.kind];
              const { name, server, address, exitNode, devices } = vpnDetails(row, read);
              return (
                <div key={row.id} className="border-t py-2 text-sm first-of-type:border-t-0">
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      {page === 'remote-access' ? (
                        <Link
                          {...pageLink(page, row.kind === 'openvpn' ? 'openvpn' : 'wireguard')}
                          onClick={navigate}
                          className="flex min-h-7 items-center gap-1 rounded-md hover:underline pointer-coarse:min-h-11"
                        >
                          {kind}
                          <ChevronRightIcon aria-hidden className="size-3.5 text-muted-foreground" />
                        </Link>
                      ) : (
                        <p className="wrap-anywhere">{page === 'vpn-client' ? (tunnel?.label ?? row.id) : (name ?? kind)}</p>
                      )}
                      {page === 'vpn-client' && (
                        <p className="text-xs text-muted-foreground">
                          {kind} {row.killSwitch === true && <>· {tx('vpn-client', 'profiles.killSwitchOn')}</>}
                        </p>
                      )}
                    </div>
                    <span
                      className={cn(
                        'max-w-1/2 text-right text-xs font-medium',
                        vpnFault(row)
                          ? 'text-warning'
                          : row.state === 'idle' || row.state === 'connecting'
                            ? 'text-muted-foreground'
                            : 'text-success',
                      )}
                    >
                      {vpnWord(row)}
                    </span>
                  </div>
                  {(server ?? address ?? exitNode) !== undefined && (
                    <dl>
                      {server !== undefined && <Fact label={tx('dashboard', 'vpn.server')} value={server} />}
                      {address !== undefined && <Fact label="IP" value={address} />}
                      {exitNode !== undefined && (
                        <Fact label={tx('tailscale', 'devices.exitNode')} value={exitNode} copy={false} />
                      )}
                    </dl>
                  )}
                  {devices.length > 0 && (
                    <ul className="mt-1 border-l pl-3">
                      {devices.slice(0, DEVICES).map((device) => (
                        <DeviceEntry key={device.id} device={device} />
                      ))}
                    </ul>
                  )}
                </div>
              );
            })}
          </section>
        );
      })}
    </div>
  );
}
