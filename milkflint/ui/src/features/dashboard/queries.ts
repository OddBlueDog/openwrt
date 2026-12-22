// What Home reads (see ARCHITECTURE.md). Its widgets share these, and the
// pages' own queries where Home reads the same thing: two readers on one key
// make one call.
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type BuiltinPort, getBuiltinPorts, getNeighbors } from '@/lib/api/network';
import type { OvpnStatus } from '@/lib/api/openvpn';
import type { WgStatus } from '@/lib/api/wireguard';
import { type Every, type LiveQuery, liveQuery, type RouterQuery, settingsQuery, staticQuery } from '@/lib/query/options';
import type { AdGuardStatus } from '../adguardhome/api';
import { adguardQueries } from '../adguardhome/queries';
import type { BanipStatus } from '../banip/api';
import { banipQueries } from '../banip/queries';
import { type DcStatus, getStatus as getDeviceControlStatus, pause, resume } from '../device-control/api';
import { ovpnStatusQuery, wgStatusQuery } from '../remote-access/queries';
import type { Task } from '../schedules/model';
import { loadVlans } from '../vlans/api';
import type { VlanData } from '../vlans/model';
import { loadAllGuests } from '../wifi-guest/api';
import { getHomeHistory, getLineSpeed, getSensorHistory, type HomeHistory, type SensorHistory, setLineSpeed } from './api';
import { type ConnectionsSummary, readConnections } from './connections-summary';
import { getReadings, NEIGHBORS_MS, type Neighbors, POLL_MS, type Readings } from './readings';
import {
  loadPeople,
  loadTasks,
  loadUsage,
  type OvpnServer,
  ovpnServer,
  peerNames,
  type People,
  type Usage,
  type VpnTunnel,
  vpnTunnels,
} from './reads';
import type { LineSpeed } from './traffic-map/model';

type Guests = Awaited<ReturnType<typeof loadAllGuests>>;

export const dashboardQueries = {
  /** the router's readings, every 2 s */
  readings: (): LiveQuery<Readings> => liveQuery(['dashboard', 'readings'], getReadings, POLL_MS),
  /** two minutes of 2-second metrics recorded in RAM on the router (seeds Home and Wi-Fi charts on load and focus) */
  history: (): LiveQuery<HomeHistory | null> =>
    liveQuery(['dashboard', 'history'], () => getHomeHistory().catch(() => null), 60_000),
  /** the wired devices online (the neighbour table): null when the router can't say */
  neighbors: (): LiveQuery<Neighbors | null> =>
    liveQuery(['dashboard', 'neighbors'], () => getNeighbors().catch(() => null), NEIGHBORS_MS),
  /** the internet line's speed, as typed on the traffic map */
  lineSpeed: (): RouterQuery<LineSpeed> => settingsQuery(['dashboard', 'line-speed'], getLineSpeed),
  /** the board's Ethernet ports: null when the router can't say */
  builtinPorts: (): RouterQuery<BuiltinPort[] | null> =>
    staticQuery(['dashboard', 'builtin-ports'], () => getBuiltinPorts().catch(() => null)),
  /** the connections' summary and the names in it; each widget asks at its own pace */
  connections: (every: Every<ConnectionsSummary>): LiveQuery<ConnectionsSummary> =>
    liveQuery(['dashboard', 'connections'], readConnections, every),
  deviceControl: (): RouterQuery<People> => settingsQuery(['dashboard', 'device-control'], loadPeople),
  deviceControlStatus: (): LiveQuery<DcStatus> =>
    liveQuery(['dashboard', 'device-control-status'], getDeviceControlStatus, 15_000),
  tasks: (): RouterQuery<Task[]> => settingsQuery(['dashboard', 'tasks'], loadTasks),
  usage: (): LiveQuery<Usage | 'off' | 'missing'> => liveQuery(['dashboard', 'usage'], loadUsage, 60_000),
  /** the guest networks, as Subnets & VLANs and Guest Wi-Fi read them */
  guest: (): RouterQuery<VlanData> => settingsQuery(['dashboard', 'guest'], loadVlans),
  guestDevices: (): LiveQuery<Guests> => liveQuery(['dashboard', 'guest-devices'], loadAllGuests, 30_000),
  /** shared with banIP's page, read here every 30 s */
  banip: (): LiveQuery<BanipStatus> => banipQueries.statusEvery30s(),
  /** shared with AdGuard Home's page, read here every 30 s */
  adguard: (): LiveQuery<AdGuardStatus> => adguardQueries.status(30_000),
  /** shared with Remote access and the VPN pages, read here every 10 s */
  tunnels: (): LiveQuery<WgStatus> => wgStatusQuery(10_000),
  /** the VPN page's tunnels, in order, with their names */
  vpnTunnels: (): RouterQuery<VpnTunnel[]> => settingsQuery(['dashboard', 'vpn-tunnels'], vpnTunnels),
  peerNames: (): RouterQuery<Map<string, string>> => settingsQuery(['dashboard', 'peer-names'], peerNames),
  /** Remote access's OpenVPN server and its devices */
  ovpnServer: (): RouterQuery<OvpnServer> => settingsQuery(['dashboard', 'ovpn-server'], ovpnServer),
  /** shared with Remote access and the VPN pages, read here every 10 s while there's an OpenVPN server or tunnel */
  ovpnStatus: (): LiveQuery<OvpnStatus> => ovpnStatusQuery(10_000),
  /** the recorded temperatures, at the recorder's pace (10 s); `load` is the sample one under `pnpm dev` without sensors */
  sensorHistory: (sample: boolean, load: () => Promise<SensorHistory>): LiveQuery<SensorHistory> =>
    liveQuery(['dashboard', 'sensor-history', sample ? 'sample' : 'router'], sample ? load : getSensorHistory, 10_000),
};

/** Keep the line's speed; the map measures against it once it went through. */
export function useSaveLineSpeed(): UseMutationResult<void, Error, LineSpeed> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: setLineSpeed,
    onSuccess: () => client.invalidateQueries({ queryKey: dashboardQueries.lineSpeed().queryKey }),
  });
}

/** Pause a device or group (Device control), or resume it; the widget's state reads again after. */
export function usePauseDevice(): UseMutationResult<void, Error, { macs: readonly string[]; until: number | null | 'resume' }> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: ({ macs, until }) => (until === 'resume' ? resume(macs) : pause(macs, until)),
    onSettled: () => client.invalidateQueries({ queryKey: dashboardQueries.deviceControlStatus().queryKey }),
  });
}
