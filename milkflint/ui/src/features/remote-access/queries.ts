// What the Remote access page reads and writes (see ARCHITECTURE.md). The
// WireGuard and OpenVPN status reads are the VPN pages' both, and Home's: one
// key each, one call.
import { type QueryClient, useMutation, type UseMutationResult } from '@tanstack/react-query';
import { deviceFiles, type DeviceFiles, getOvpnStatus, type OvpnStatus } from '@/lib/api/openvpn';
import { getWgStatus, type Keys, newKeys, type WgStatus } from '@/lib/api/wireguard';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { loadServer } from './api';
import type { ServerData } from './model';
import { OVPN } from './sections';

/** WireGuard's tunnels, as Remote access, the VPN and Home read them: every 5 s, or at the reader's own pace. */
export const wgStatusQuery = (every = 5000): LiveQuery<WgStatus> => liveQuery(['wireguard', 'status'], getWgStatus, every);

/** OpenVPN's instances (the server's devices, the client tunnels), as Remote access, the VPN and Home read them. */
export const ovpnStatusQuery = (every = 5000): LiveQuery<OvpnStatus> => liveQuery(['openvpn', 'status'], getOvpnStatus, every);

export const remoteAccessQueries = {
  settings: (): RouterQuery<ServerData> => settingsQuery(['remote-access', 'settings'], loadServer),
  status: (): LiveQuery<WgStatus> => wgStatusQuery(),
  ovpnStatus: (): LiveQuery<OvpnStatus> => ovpnStatusQuery(),
  /** a device's certificate and keys, for its .ovpn: read when its sheet shows it, kept while the page is open */
  ovpnFiles: (device: string): RouterQuery<DeviceFiles | undefined> =>
    settingsQuery(['remote-access', 'ovpn-files', device], () => deviceFiles(OVPN, device)),
};

/** A new key pair and preshared key, made on the router. */
export function useNewKeys(): UseMutationResult<Keys, Error, void> {
  return useMutation({ mutationFn: newKeys });
}

/** Forget a device's files once it's gone (a new device never reuses its name, but the cache needn't keep them). */
export function forgetOvpnFiles(client: QueryClient, device: string): void {
  client.removeQueries({ queryKey: ['remote-access', 'ovpn-files', device] });
}
