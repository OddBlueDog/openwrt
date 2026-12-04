// The ports something on the router already listens on, so a page doesn't
// give one to another service (and open it to the internet for the wrong
// one). From the VPN pages' router side, which reads the kernel's tables.
import { z } from 'zod';
import { call } from '@/lib/ubus';

/** UDP: every socket's port (WireGuard's own included). TCP: the ports with a listener. */
export async function portsInUse(proto: 'udp' | 'tcp'): Promise<number[]> {
  return (await call('milkflint.vpn', `${proto}_ports`, {}, z.object({ ports: z.array(z.number()) }))).ports;
}
