// A port's place in the VLANs, two ways round. As OpenWrt stores it (and
// LuCI's bridge VLAN table edits it), each VLAN lists its ports with flags:
// tagged or untagged, and `*` for the VLAN untagged frames arriving on the
// port join (its PVID, LuCI's "primary"). As the page shows it, each port
// is one network, several networks (a
// trunk: tagged, with one untagged), or not used. Plain functions, so the
// tests check every case.

/** A port's membership of one VLAN. */
export interface Member {
  /** Frames leave with the VLAN's tag; otherwise without one. */
  tagged: boolean;
  /** Frames arriving without a tag join this VLAN. */
  pvid: boolean;
}

/** port -> its membership of one VLAN; a port missing isn't a member. */
export type Members = Record<string, Member>;

/**
 * One entry of a bridge-vlan's `ports` list ("lan1:u*", "lan2:t", "lan3"),
 * as netifd reads it: no flag is untagged. Which VLAN is a port's primary
 * can't be told from one entry (withPrimaries, bridge.ts).
 */
export function parseSpec(spec: string): { port: string; member: Member } {
  const at = spec.lastIndexOf(':');
  const flags = at < 0 ? '' : spec.slice(at + 1);
  // a name with a colon in it and no flags after it ("a:b") keeps its colon
  if (at < 0 || !/^[ut*]*$/.test(flags)) return { port: spec, member: { tagged: false, pvid: false } };
  return { port: spec.slice(0, at), member: { tagged: flags.includes('t'), pvid: flags.includes('*') } };
}

/** The list entry for a membership, always with its flags: "lan1:u*", "lan2:t". */
export function specOf(port: string, m: Member): string {
  return `${port}:${m.tagged ? 't' : 'u'}${m.pvid ? '*' : ''}`;
}

/** A VLAN's `ports` list as members. A port listed twice keeps its last entry, as netifd does. */
export function membersOf(specs: readonly string[]): Members {
  const out: Members = {};
  for (const s of specs) {
    const { port, member } = parseSpec(s);
    out[port] = member;
  }
  return out;
}

/** A VLAN's members as its `ports` list, in the order of `order` (ports it doesn't name last, by name). */
export function specsOf(members: Members, order: readonly string[]): string[] {
  const rank = (p: string): number => {
    const i = order.indexOf(p);
    return i < 0 ? order.length : i;
  };
  return Object.keys(members)
    .sort((a, b) => (rank(a) === rank(b) ? a.localeCompare(b, 'en', { numeric: true }) : rank(a) - rank(b)))
    .flatMap((p) => {
      const m = members[p];
      return m === undefined ? [] : [specOf(p, m)];
    });
}

/** A VLAN the page knows by a key that stays while its VLAN ID is edited. */
export interface KeyedMembers {
  key: string;
  members: Members;
}

/** What a port does, as the page shows it. */
export type PortView =
  /** in no VLAN: nothing reaches it */
  | { mode: 'off' }
  /** one network, untagged: for a computer, a camera, a printer */
  | { mode: 'access'; vlan: string }
  /** several networks on one cable: for a managed switch or an access point */
  | { mode: 'trunk'; native: string | undefined; tagged: string[] }
  /** set in LuCI in a way the two above don't cover (untagged in two VLANs, a tagged PVID) */
  | { mode: 'custom' };

/** What `port` does across `vlans` (each by its key). */
export function portView(port: string, vlans: readonly KeyedMembers[]): PortView {
  const mine = vlans.flatMap((v) => {
    const m = v.members[port];
    return m === undefined ? [] : [{ key: v.key, m }];
  });
  if (mine.length === 0) return { mode: 'off' };
  const untagged = mine.filter((x) => !x.m.tagged);
  const tagged = mine.filter((x) => x.m.tagged);
  // a tagged VLAN can't take untagged frames, and an untagged one that doesn't is LuCI's own
  if (tagged.some((x) => x.m.pvid) || untagged.length > 1 || untagged.some((x) => !x.m.pvid)) return { mode: 'custom' };
  const native = untagged[0]?.key;
  if (tagged.length === 0 && native !== undefined) return { mode: 'access', vlan: native };
  return { mode: 'trunk', native, tagged: tagged.map((x) => x.key) };
}

/** `members` without `port`. */
function without(members: Members, port: string): Members {
  return Object.fromEntries(Object.entries(members).filter(([p]) => p !== port));
}

/** `vlans` with `port` doing what `view` says, every other port as it was. A custom view leaves the port as it is. */
export function withPortView<T extends KeyedMembers>(vlans: readonly T[], port: string, view: PortView): T[] {
  if (view.mode === 'custom') return [...vlans];
  return vlans.map((v) => {
    const members = without(v.members, port);
    let m: Member | undefined;
    if (view.mode === 'access' && view.vlan === v.key) m = { tagged: false, pvid: true };
    if (view.mode === 'trunk') {
      if (view.native === v.key) m = { tagged: false, pvid: true };
      else if (view.tagged.includes(v.key)) m = { tagged: true, pvid: false };
    }
    if (m !== undefined) members[port] = m;
    return { ...v, members };
  });
}

/**
 * One cell of LuCI's table set: `port` in VLAN `key` as `member` (or out of it),
 * as LuCI does it. A port takes untagged frames into one VLAN only, so making
 * one its PVID takes that from the others.
 */
export function withMember<T extends KeyedMembers>(
  vlans: readonly T[],
  key: string,
  port: string,
  member: Member | undefined,
): T[] {
  return vlans.map((v) => {
    const members = v.key === key && member === undefined ? without(v.members, port) : { ...v.members };
    if (v.key === key) {
      if (member !== undefined) members[port] = member;
    } else {
      const m = members[port];
      if (member?.pvid === true && m?.pvid === true) members[port] = { ...m, pvid: false };
    }
    return { ...v, members };
  });
}

/** The ports in a VLAN, in `order`. */
export function portsIn(members: Members, order: readonly string[]): string[] {
  return order.filter((p) => members[p] !== undefined);
}

/** How a port carries one network: not at all, untagged (its devices plug in there), or tagged (to a switch or access point). */
export type Role = 'off' | 'untagged' | 'tagged';

/** How `port` carries VLAN `key`. */
export function roleOf(vlans: readonly KeyedMembers[], key: string, port: string): Role {
  const m = vlans.find((v) => v.key === key)?.members[port];
  if (m === undefined) return 'off';
  return m.tagged ? 'tagged' : 'untagged';
}

/**
 * `port` carrying VLAN `key` as `role`, its other networks kept: untagged
 * makes it the port's one untagged network (the one before it leaves the
 * port, or stays tagged if it was), tagged adds it to the networks the port
 * carries tagged. A port set up in LuCI's own way changes only in `key`.
 */
export function withRole<T extends KeyedMembers>(vlans: readonly T[], key: string, port: string, role: Role): T[] {
  const view = portView(port, vlans);
  if (view.mode === 'custom') {
    const member: Member | undefined =
      role === 'off' ? undefined : role === 'tagged' ? { tagged: true, pvid: false } : { tagged: false, pvid: true };
    return withMember(vlans, key, port, member);
  }
  let native = view.mode === 'access' ? view.vlan : view.mode === 'trunk' ? view.native : undefined;
  let tagged = view.mode === 'trunk' ? view.tagged.filter((k) => k !== key) : [];
  if (native === key) native = undefined;
  if (role === 'untagged') native = key;
  if (role === 'tagged') tagged = [...tagged, key];
  let next: PortView;
  if (tagged.length > 0) next = { mode: 'trunk', native, tagged };
  else if (native !== undefined) next = { mode: 'access', vlan: native };
  else next = { mode: 'off' };
  return withPortView(vlans, port, next);
}
