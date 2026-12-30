import { tx } from '@/i18n/core';
// What the page can tell a reader without another reading: why a saved rule
// has matched nothing, and which saved rule already takes a connection.
// Both follow the worker's chains (priorities/nft.rs).
import { isIpv4, isMac } from '@/lib/schemas';
import type { Conn } from '../lan/connections-api';
import { type DeviceIndex, ruleTakes, sourceOf } from './priority-candidates';
import { devicePolicy, type PolicyPage, type PriorityContext, routeSkip, sourceNetwork } from './priority-context';
import { type PriorityDevice, deviceKey } from './priority-devices';
import { connectionProblem } from './priority-eligibility';
import { markingLabel } from './priority-match';
import { type PriorityRule, ruleProblem } from './priority-presets';

export type SilentReason = { title: string; text: string } & (
  { kind: 'route'; policy: PolicyPage } | { kind: 'guest' | 'mark' | 'absent' }
);

/**
 * Why a rule that has matched nothing can't, or isn't likely to: the first
 * cause the saved settings and the device list establish. undefined when
 * there is none to name (the app may simply not be running).
 *
 * @param known the device list has been read: a device missing from it is not seen by the router
 */
export function silentReason(
  rule: PriorityRule,
  device: PriorityDevice | undefined,
  known: boolean,
  context?: PriorityContext,
): SilentReason | undefined {
  const key = deviceKey(rule.device);
  const frame = isMac(key) ? key : device?.mac;
  const single = isMac(key) || (!key.includes('/') && (isIpv4(key) || key.includes(':')));
  const addresses = isMac(key) ? (device?.ips ?? []) : single ? [key] : [];
  const policy = single ? devicePolicy(addresses.length > 0 ? addresses : [''], frame, context) : undefined;
  if (policy !== undefined && policy !== 'unknown')
    return {
      kind: 'route',
      policy,
      title: tx('priorities', 'priorityFinder.aRoutingPolicySkipsThisDevice'),
      text: tx('priorities', 'priorityReasons.aVPNOrRoutingPolicyPicksThis'),
    };
  if (rule.preset === true && addresses.length > 0 && addresses.every((ip) => sourceNetwork(ip, context)?.main === false))
    return {
      kind: 'guest',
      title: tx('priorities', 'priorityReasons.thisDeviceIsOnAGuestOr'),
      text: tx('priorities', 'priorityReasons.gamingPresetsRunOnTheMainNetwork'),
    };
  if (rule.preset !== true && rule.matchDscp !== undefined && rule.matchDscp !== 0)
    return {
      kind: 'mark',
      title: tx('priorities', 'priorityReasons.thisRuleWaitsForTrafficTheDevice'),
      text:
        tx('priorities', 'priorityReasons.existingDSCPIsSetTo') +
        markingLabel(rule.matchDscp) +
        tx('priorities', 'priorityReasons.soOnlyPacketsThatArriveWithThat'),
    };
  if (known && single && device === undefined)
    return {
      kind: 'absent',
      title: tx('priorities', 'priorityReasons.theRouterDoesntSeeThisDeviceNow'),
      text: tx('priorities', 'priorityReasons.itMayBeSwitchedOffOrUsing'),
    };
  return undefined;
}

/**
 * The saved rule that takes a connection's outgoing packets, in the worker's
 * order: explicit rules as listed, then the main network's gaming presets.
 * Read for unmarked traffic, which is what most devices send: a rule that
 * waits for another mark is passed over. undefined: none, or the device is
 * one no rule reaches.
 */
export function coveringRule(
  c: Conn,
  rules: readonly PriorityRule[],
  index: DeviceIndex,
  context?: PriorityContext,
): { index: number; rule: PriorityRule } | undefined {
  if (connectionProblem(c, context) !== undefined) return undefined;
  const owner = deviceKey(c.owner);
  if (routeSkip(c.owner, index.names.get(owner)?.mac, context) === 'skipped') return undefined;
  const main = sourceNetwork(c.owner, context)?.main !== false;
  const sourceKey = sourceOf(c.owner, index).key;
  const live = rules
    .map((rule, i) => ({ index: i, rule }))
    .filter(({ rule }) => rule.enabled && ruleProblem(rule) === undefined && (rule.matchDscp ?? 0) === 0);
  return [...live.filter(({ rule }) => rule.preset !== true), ...live.filter(({ rule }) => rule.preset === true)].find(
    ({ rule }) => ruleTakes(rule, c, owner, sourceKey, main),
  );
}
