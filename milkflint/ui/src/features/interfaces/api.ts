// Interfaces & devices' router side: /etc/config/network, the network labels
// in /etc/config/milkflint, the board's own ports, and netifd starting,
// stopping and restarting an interface. What netifd has up now is read with
// lib/api/network's getInterfaces and getDevices.
import { type BuiltinPort, getBuiltinPorts } from '@/lib/api/network';
import { getConfig, type Section } from '@/lib/api/uci';
import { exec } from '@/lib/ubus';

export interface NetworkConfig {
  network: Section[];
  milkflint: Section[];
  firewall?: Section[] | undefined;
  mwan3?: Section[] | undefined;
  /** the router's own Ethernet ports (empty when the board doesn't list them) */
  ports: BuiltinPort[];
}

export async function loadConfig(): Promise<NetworkConfig> {
  const [network, milkflint, firewall, mwan3, ports] = await Promise.all([
    getConfig('network'),
    getConfig('milkflint').catch((): Section[] => []),
    getConfig('firewall').catch((): Section[] => []),
    getConfig('mwan3').catch((): Section[] => []),
    getBuiltinPorts().catch((): BuiltinPort[] => []),
  ]);
  return { network, milkflint, firewall, mwan3, ports };
}

/** netifd starts the interface (an interface already up is left as it is). */
export function interfaceUp(name: string): Promise<void> {
  return exec('network.interface', 'up', { interface: name });
}

/** netifd stops the interface until it's started again or the router restarts (a config reload leaves it stopped). */
export function interfaceDown(name: string): Promise<void> {
  return exec('network.interface', 'down', { interface: name });
}

/**
 * A stop and a start, as ifup does it. Both calls are made in the same tick,
 * so they go to the router as one request, which uhttpd runs one call after
 * the other: the start still comes when the stop takes away the address this
 * page reaches the router at (restarting lan from the home network).
 */
export async function interfaceRestart(name: string): Promise<void> {
  await Promise.all([interfaceDown(name), interfaceUp(name)]);
}
