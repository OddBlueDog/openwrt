import { tx } from '@/i18n/core';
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
  if (c.owner === 'router') return tx('priorities', 'priorityEligibility.trafficFromTheRouterItselfIsOutside');
  if (c.inbound) return tx('priorities', 'priorityEligibility.thisConnectionWasStartedFromOutsideChoose');
  if (address.safeParse(c.owner).success && !unsupportedOwner(c.owner, context) && outsideSources(c.owner, context))
    return tx('priorities', 'priorityEligibility.thisAddressIsOutsideTheHomeGuest');
  if (!usableOwner(c.owner, context)) return tx('priorities', 'priorityEligibility.noEligibleClientAddressRouterAndRemote');
  if (c.l4 !== 'udp' && c.l4 !== 'tcp') return tx('priorities', 'priorityEligibility.onlyTCPAndUDPServicesCanBe');
  if (!address.safeParse(c.remote).success || [c.owner, c.remote].some((ip) => ip.includes(':') !== (c.l3 === 'ipv6')))
    return tx('priorities', 'priorityEligibility.checkTheOwnerAndServerIPVersions');
  if (deviceKey(c.owner) === deviceKey(c.remote) || localEndpoint(c.remote, context))
    return tx('priorities', 'priorityEligibility.localRouterAndSpecialDestinationsAreOutside');
  if (!validPort(c.rport)) return tx('priorities', 'priorityEligibility.thisConnectionHasNoValidRemoteService');
  return undefined;
}
