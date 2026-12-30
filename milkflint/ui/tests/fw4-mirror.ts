// What OpenWrt's firewall (fw4) says of a firewall config, for the tests
// that can't run it: the lines `fw4 check` prints for the sections it leaves
// out, as fw4.uc (OpenWrt 25.12) words them. It reads the sections in its
// order (sets, zones, rules, forwardings, port forwards, NAT), stops at a
// section's first bad option, and reads options before `enabled`: so a
// section that is off but names a zone that is off is "skipped due to
// invalid options" too. Mirrored: a zone named that isn't there or is off, a
// forwarding without both ends, a set named that isn't there or is off, a
// MARK rule without its mark, a target that needs a source zone without one,
// a port forward without the zone its target needs. Not mirrored: options
// fw4 doesn't know, families, reflection, includes. A router test puts the
// household's states through the real fw4: the
// Firewall page must show nothing for any, and this mirror must skip the
// sections fw4 skips.
import { fw4Ids, fw4Off } from '../src/features/firewall/model.ts';
import type { Section } from '../src/lib/api/uci.ts';

/** `fw4 check`'s output for `firewall`, as far as it's mirrored (its nft check always passes here). */
export function fw4Check(firewall: readonly Section[]): string {
  const names = fw4Ids(firewall);
  const ids = new Map(firewall.map((s, i) => [s, names[i] ?? s['.name']]));
  const out: string[] = [];
  const warn = (s: Section, msg: string): void => {
    const name = s['name'];
    out.push(`[!] Section ${ids.get(s) ?? ''}${typeof name === 'string' ? ` (${name})` : ''} ${msg}`);
  };
  const of = (type: string): Section[] => firewall.filter((s) => s['.type'] === type);
  const zones = new Set<string>();
  const sets = new Set<string>();

  /** fw4's parse_opt: a single value; undefined (and a warning) when it's a list. */
  const one = (s: Section, opt: string): string | undefined | false => {
    const v = s[opt];
    if (Array.isArray(v)) {
      warn(s, `option '${opt}' must not be a list`);
      return false;
    }
    return v;
  };
  /** A zone reference: '*' or a zone that's on; false (warned) when it's neither or a required one is missing. */
  const zoneRef = (s: Section, opt: string, required: boolean): string | undefined | false => {
    const v = one(s, opt);
    if (v === false) return false;
    if (v === undefined) {
      if (!required) return undefined;
      warn(s, `option '${opt}' is mandatory but not set`);
      return false;
    }
    if (v !== '*' && !zones.has(v)) {
      warn(s, `option '${opt}' specifies invalid value '${v}'`);
      return false;
    }
    return v;
  };
  /** A set match ("[!]name [src|dest…]"): the set's name. */
  const setName = (s: Section): string | undefined | false => {
    const v = one(s, 'ipset');
    if (v === false || v === undefined) return v;
    const name = /^!?\s*(\S+)/.exec(v)?.[1];
    if (name === undefined) {
      warn(s, `option 'ipset' specifies invalid value '${v}'`);
      return false;
    }
    return name;
  };
  /** The options read, then `enabled`: whether to go on with the section. */
  const taken = (s: Section, valid: boolean): boolean => {
    if (!valid) warn(s, 'skipped due to invalid options');
    else if (fw4Off(s)) warn(s, 'is disabled, ignoring section');
    return valid && !fw4Off(s);
  };

  for (const s of of('ipset')) {
    const name = one(s, 'name');
    if (name === undefined) warn(s, "option 'name' is mandatory but not set");
    if (!taken(s, typeof name === 'string')) continue;
    const match = s['match'];
    if (match === undefined || match.length === 0) warn(s, 'has no datatypes assigned');
    else if (typeof name === 'string') sets.add(name);
  }
  for (const s of of('zone')) {
    const name = one(s, 'name');
    if (name === undefined) warn(s, "option 'name' is mandatory but not set");
    if (taken(s, typeof name === 'string') && typeof name === 'string') zones.add(name);
  }
  for (const s of of('rule')) {
    const src = zoneRef(s, 'src', false);
    const dest = src !== false && zoneRef(s, 'dest', false);
    const set = dest !== false && setName(s);
    if (!taken(s, set !== false)) continue;
    const target = (typeof s['target'] === 'string' ? s['target'] : 'drop').toLowerCase();
    if ((target === 'helper' || target === 'notrack') && (src === undefined || src === '*'))
      warn(s, `must specify a source zone for target '${target}'`);
    else if (target === 'mark' && s['set_mark'] === undefined && s['set_xmark'] === undefined)
      warn(s, "must specify option 'set_mark' or 'set_xmark' for target 'mark'");
    else if (typeof set === 'string' && !sets.has(set)) warn(s, `references unknown set '${set}'`);
  }
  for (const s of of('forwarding')) {
    const src = zoneRef(s, 'src', true);
    taken(s, src !== false && zoneRef(s, 'dest', true) !== false);
  }
  for (const s of of('redirect')) {
    const src = zoneRef(s, 'src', false);
    const dest = src !== false && zoneRef(s, 'dest', false);
    const set = dest !== false && setName(s);
    const refl = s['reflection_zone'];
    const reflList = refl === undefined ? [] : Array.isArray(refl) ? refl : [refl];
    const badRefl = reflList.find((z) => !zones.has(z));
    if (set !== false && badRefl !== undefined) warn(s, `option 'reflection_zone' specifies invalid value '${badRefl}'`);
    if (!taken(s, set !== false && badRefl === undefined)) continue;
    const target = (typeof s['target'] === 'string' ? s['target'] : 'dnat').toLowerCase();
    if (typeof set === 'string' && !sets.has(set)) warn(s, `references unknown set '${set}'`);
    else if (target === 'dnat' && src === undefined) warn(s, 'has no source specified');
    else if (target === 'dnat' && src === '*') warn(s, "must not have source '*' for dnat target");
    else if (target === 'snat' && dest === undefined) warn(s, 'has no destination specified');
  }
  for (const s of of('nat')) taken(s, zoneRef(s, 'src', false) !== false);
  out.push('Ruleset passes nftables check.');
  return out.join('\n');
}

/** What fw4 leaves out that it would otherwise take ("is disabled" isn't that): the sections' names in its warnings. */
export function fw4Skipped(output: string): string[] {
  const skip =
    /(skipped due to invalid options|references unknown set '[^']*'|must specify .*|must not have .*|has no (source|destination) specified|has no datatypes assigned|ignoring section)$/;
  const ids = output
    .split('\n')
    .map((l) => l.trim().replace(/^\[!\]\s*/, ''))
    .filter((l) => skip.test(l) && !l.endsWith('is disabled, ignoring section'))
    .map((l) => /^Section (\S+)/.exec(l)?.[1])
    .filter((id) => id !== undefined);
  return [...new Set(ids)].sort();
}
