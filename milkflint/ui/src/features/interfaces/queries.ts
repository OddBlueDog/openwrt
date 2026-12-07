// What Interfaces & devices reads and does (see ARCHITECTURE.md). The live
// interfaces are the Internet page's read (internetQueries.interfaces), which
// this page and Static routes share; Static routes reads the config here too.
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { getDevices, type NetworkDevice } from '@/lib/api/network';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { internetQueries } from '../internet/queries';
import { interfaceDown, interfaceRestart, interfaceUp, loadConfig, type NetworkConfig } from './api';

export const interfacesQueries = {
  /** /etc/config/network with the network labels and the board's ports */
  config: (): RouterQuery<NetworkConfig> => settingsQuery(['interfaces', 'config'], loadConfig),
  /** the devices netifd has now, every 5 s */
  devices: (): LiveQuery<Record<string, NetworkDevice>> => liveQuery(['interfaces', 'devices'], getDevices, 5000),
};

export type InterfaceAction = 'start' | 'stop' | 'restart';

const actions: Record<InterfaceAction, (name: string) => Promise<void>> = {
  start: interfaceUp,
  stop: interfaceDown,
  restart: interfaceRestart,
};

/** Start, stop or restart an interface. */
export function useInterfaceAction(): UseMutationResult<void, Error, { name: string; action: InterfaceAction }> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: ({ name, action }) => actions[action](name),
    onSettled: () => client.invalidateQueries({ queryKey: internetQueries.interfaces().queryKey }),
  });
}
