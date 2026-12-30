import { list, type Section, str } from './uci';

// fw4 accepts a single boolean, with a default only when omitted.
// Keep in step with milkflint-sys/src/zones.rs and cake-shaper.
function flag(value: unknown, fallback: boolean): boolean | undefined {
  if (value === undefined) return fallback;
  if (typeof value !== 'string') return undefined;
  if (['1', 'on', 'true', 'yes'].includes(value)) return true;
  if (['0', 'off', 'false', 'no'].includes(value)) return false;
  return undefined;
}

/** Rules and zones are on by default. */
export function fw4Enabled(section: Section): boolean {
  return flag(section['enabled'], true) === true;
}

/** A zone that is on, with a valid name and masquerading switches. */
export function activeZone(zone: Section): zone is Section & { name: string } {
  return (
    zone['.type'] === 'zone' &&
    /^[a-zA-Z_.][a-zA-Z0-9/_.-]*$/.test(str(zone, 'name') ?? '') &&
    fw4Enabled(zone) &&
    flag(zone['masq'], false) !== undefined &&
    flag(zone['masq6'], false) !== undefined
  );
}

/** An old, disabled zone can still list the same network as the live one. */
export function networkZone(firewall: readonly Section[], network: string): string | undefined {
  return str(
    firewall.find((s) => activeZone(s) && list(s, 'network').includes(network)),
    'name',
  );
}
