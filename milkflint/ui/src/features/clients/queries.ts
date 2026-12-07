// What All devices reads (see ARCHITECTURE.md).
import type { QueryClient } from '@tanstack/react-query';
import { sharedQueries } from '@/lib/query/shared';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { deviceStatus } from '../device-control/api';
import { type ClientsData, type LimitsData, loadClients, loadLimits } from './api';

/** null: no Device control rule names the device (a query can't hold undefined) */
export type DeviceControlStatus = NonNullable<Awaited<ReturnType<typeof deviceStatus>>> | null;

export const clientsQueries = {
  /** every device the router knows of, every 5 s */
  devices: (): LiveQuery<ClientsData> => liveQuery(['clients', 'devices'], loadClients, 5000),
  /** when the router first saw each device: read once the sheet opens */
  seen: sharedQueries.seen,
  /** the devices' speed limits, and the settings their sheet speaks of: read once, and again after a save */
  limits: (): RouterQuery<LimitsData> => settingsQuery(['clients', 'limits'], loadLimits),
  /** a device's Device control state (router mode only): read once the sheet opens */
  control: (mac: string): RouterQuery<DeviceControlStatus> =>
    settingsQuery(['clients', 'device-control', mac], async () => (await deviceStatus(mac)) ?? null),
};

/** The list read again now: after devices are forgotten (no UCI save, so nothing else refreshes it). */
export function refreshDevices(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ queryKey: clientsQueries.devices().queryKey });
}
