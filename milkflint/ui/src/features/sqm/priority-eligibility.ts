import { z } from 'zod';
import type { Conn } from '../lan/connections-api';
import { type EndpointContext, localEndpoint, outsideSources, unsupportedOwner } from './priority-context';
import { deviceKey } from './priority-devices';

const address = z.union([z.ipv4(), z.ipv6()]);
const validPort = (value: number | null): value is number =>
  value !== null && Number.isInteger(value) && value >= 1 && value <= 65535;

export function usableOwner(ip: string, context?: EndpointContext): boolean {
  return address.safeParse(ip).success && !unsupportedOwner(ip, context) && !outsideSources(ip, context);
}

export function connectionProblem(c: Conn, context?: EndpointContext): string | undefined {
  if (c.owner === 'router') return 'Traffic from the router itself is outside LAN rules.';
  if (c.inbound) return 'This connection was started from outside. Choose an outgoing connection.';
  if (address.safeParse(c.owner).success && !unsupportedOwner(c.owner, context) && outsideSources(c.owner, context))
    return 'This address is outside the home, guest and VLAN networks that priority rules cover.';
  if (!usableOwner(c.owner, context)) return 'No eligible client address. Router and remote access traffic are excluded.';
  if (c.l4 !== 'udp' && c.l4 !== 'tcp') return 'Only TCP and UDP services can be used here.';
  if (!address.safeParse(c.remote).success || [c.owner, c.remote].some((ip) => ip.includes(':') !== (c.l3 === 'ipv6')))
    return 'Check the owner and server IP versions before creating a rule.';
  if (deviceKey(c.owner) === deviceKey(c.remote) || localEndpoint(c.remote, context))
    return 'Local, router and special destinations are outside internet priorities.';
  if (!validPort(c.rport)) return 'This connection has no valid remote service port.';
  return undefined;
}
