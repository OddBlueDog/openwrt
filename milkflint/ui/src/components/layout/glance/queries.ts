import { queryOptions, useQuery } from '@tanstack/react-query';
import { type Readings, READINGS_KEY } from '@/features/dashboard/readings';
import { ovpnStatusQuery, wgStatusQuery } from '@/features/remote-access/queries';
import { tailscaleQueries } from '@/features/tailscale/queries';
import { type RouterQuery, settingsQuery } from '@/lib/query/options';
import { useRouterMode } from '@/lib/router-mode';
import { UbusError, UbusStatus } from '@/lib/ubus';
import { openVpnOff, readLinks } from './api';
import { overview, type Connections, type Overview, vpnRows } from './model';

const INTERVAL = 30_000;
export const glanceQueries = {
  links: (ap: boolean, every = INTERVAL): RouterQuery<Connections> =>
    queryOptions<Connections>({
      queryKey: ['shell', 'glance', ap],
      refetchInterval: every,
      refetchOnWindowFocus: 'always',
      queryFn: ({ client }) => {
        const home = client.getQueryState<Readings>(READINGS_KEY);
        return readLinks(
          ap,
          home?.status === 'success' && !home.isInvalidated && Date.now() - home.dataUpdatedAt < 5_000 ? home.data : undefined,
        );
      },
    }),
  /** read once, after a save and when the panel opens: not polled */
  openVpnOff: (): RouterQuery<boolean> => settingsQuery(['shell', 'glance-openvpn'], openVpnOff),
};

/** One observer for all three logo placements. Only running the full Home
 * sampler while open keeps a background tab from doing dashboard work. */
export function useOverview(open: boolean): { summary: Overview; refresh: () => void } {
  const mode = useRouterMode();
  const ap = mode === 'ap';
  const every = open ? 10_000 : INTERVAL;
  const links = useQuery({ ...glanceQueries.links(ap, every), enabled: mode !== undefined, staleTime: INTERVAL * 2 });
  const refreshing = links.isStale && links.isFetching;
  const data = links.isError || links.isStale ? undefined : links.data;
  const wgOn = !ap && data?.watchTunnels === true;
  const ovpnThere = !ap && data?.watchOpenVpn === true;
  const ovpnOff = useQuery({ ...glanceQueries.openVpnOff(), enabled: ovpnThere });
  const ovpnOn = ovpnThere && !ovpnOff.isPending && !ovpnOff.isError && !ovpnOff.data;
  const tsOn = !ap && data !== undefined;
  const wg = useQuery({ ...wgStatusQuery(every), enabled: wgOn });
  const ovpn = useQuery({ ...ovpnStatusQuery(every), enabled: ovpnOn });
  const ts = useQuery({ ...tailscaleQueries.status(), enabled: tsOn, refetchInterval: every });
  const rows = vpnRows(
    wgOn && !wg.isError ? wg.data : undefined,
    ovpnOn && !ovpn.isError ? ovpn.data : undefined,
    tsOn && !ts.isError ? ts.data : undefined,
    data,
  );
  const unknown =
    (wgOn && (wg.isError || wg.data?.installed === false)) ||
    (ovpnThere && ovpnOff.isError) ||
    (ovpnOn && (ovpn.isError || ovpn.data?.installed === false)) ||
    (tsOn && ts.isError && !(ts.error instanceof UbusError && ts.error.code === UbusStatus.notFound));
  const loading =
    links.isPending ||
    refreshing ||
    (wgOn && wg.isPending) ||
    (ovpnThere && ovpnOff.isPending) ||
    (ovpnOn && ovpn.isPending) ||
    (tsOn && ts.isPending);
  return {
    summary: overview(data, rows, unknown, loading),
    refresh: () => {
      void links.refetch({ cancelRefetch: false });
      if (wgOn) void wg.refetch();
      if (ovpnThere) void ovpnOff.refetch();
      if (ovpnOn) void ovpn.refetch();
      if (tsOn) void ts.refetch();
    },
  };
}
