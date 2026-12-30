// OpenWrt's configuration (UCI) through rpcd. Changes are staged in this
// session's own change set, then applied together: unchecked, or with
// rollback armed (the router undoes them unless the browser confirms).
import { z } from 'zod';
import { tx } from '@/i18n/core';
import { call, type CallOptions, exec, getSessionId, requireSession, UbusError, UbusStatus, UnreachableError } from '@/lib/ubus';

const optionValue = z.union([z.string(), z.array(z.string())]);
const sectionSchema = z
  .object({
    '.type': z.string(),
    '.name': z.string(),
    '.anonymous': z.boolean().optional(),
    '.index': z.number().optional(),
  })
  .catchall(optionValue);
export type Section = z.output<typeof sectionSchema>;

/** All sections of a config, in file order. */
export async function getConfig(config: string): Promise<Section[]> {
  const res = await call('uci', 'get', { config }, z.object({ values: z.record(z.string(), sectionSchema) }));
  return Object.values(res.values).sort((a, b) => (a['.index'] ?? 0) - (b['.index'] ?? 0));
}

/** An optional config can be absent. Other failures leave its contents unknown. */
export function missingConfig(err: unknown): undefined {
  if (err instanceof UbusError && err.code === UbusStatus.notFound) return undefined;
  throw err;
}

/** Settings for an optional package. A failed read mustn't be mistaken
 * for a fresh installation when computing the changes a page will save. */
export function emptyIfMissing(err: unknown): Section[] {
  missingConfig(err);
  return [];
}

export function str(s: Section | undefined, option: string): string | undefined {
  const v = s?.[option];
  return typeof v === 'string' ? v : undefined;
}

export function list(s: Section | undefined, option: string): string[] {
  const v = s?.[option];
  if (v === undefined) return [];
  return typeof v === 'string' ? v.split(/\s+/).filter((x) => x !== '') : v;
}

/** UCI booleans: '1', 'true', 'yes', 'on' (and the option's default when unset). */
export function bool(s: Section | undefined, option: string, fallback = false): boolean {
  const v = str(s, option);
  return v === undefined ? fallback : ['1', 'true', 'yes', 'on', 'enabled'].includes(v);
}

export type Change =
  | { op: 'set'; config: string; section: string; values: Record<string, string | string[]> }
  | { op: 'unset'; config: string; section: string; options: string[] }
  | { op: 'add'; config: string; type: string; name?: string; values: Record<string, string | string[]> }
  | { op: 'delete'; config: string; section: string }
  /** sections moved to positions 0, 1, 2…: list every section of the config to keep the rest in place */
  | { op: 'order'; config: string; sections: string[] };

/**
 * Set, or unset (undefined), options of one named section: adds the section
 * if it's missing, and deletes it when nothing would be left in it.
 */
export function sectionChanges(
  config: string,
  sections: Section[],
  name: string,
  options: Record<string, string | undefined>,
): Change[] {
  const s = sections.find((x) => x['.name'] === name);
  const values: Record<string, string> = {};
  const unset: string[] = [];
  for (const [option, value] of Object.entries(options)) {
    if (value === undefined) {
      if (s?.[option] !== undefined) unset.push(option);
    } else if (str(s, option) !== value) {
      values[option] = value;
    }
  }
  const changes: Change[] = [];
  if (Object.keys(values).length > 0) {
    changes.push(
      s === undefined ? { op: 'add', config, type: name, name, values } : { op: 'set', config, section: name, values },
    );
  }
  if (unset.length > 0) {
    const kept = Object.keys(s ?? {}).filter((k) => !k.startsWith('.') && !unset.includes(k));
    changes.push(
      kept.length === 0 && Object.keys(values).length === 0
        ? { op: 'delete', config, section: name }
        : { op: 'unset', config, section: name, options: unset },
    );
  }
  return changes;
}

/**
 * Stage changes after dropping everything this session already has staged.
 * rpcd applies all of a session's staged changes, and a rollback stages
 * again what it undid, so a save after one (the firewall's check failing)
 * would apply the undone change too, without that page's checks.
 */
export async function stage(changes: readonly Change[], session = getSessionId()): Promise<void> {
  requireSession(session);
  const staged = await call('uci', 'changes', {}, z.object({ changes: z.record(z.string(), z.unknown()) }));
  const configs = [...new Set([...Object.keys(staged.changes), ...changes.map((c) => c.config)])];
  requireSession(session);
  await revertAll(configs);
  try {
    await writeChanges(changes, session);
  } catch (err) {
    // Reads in this session include the part that was staged before the
    // error. Drop it so reopening the page shows the saved settings.
    await discardEdits(configs, session);
    throw err;
  }
}

async function writeChanges(changes: readonly Change[], session: string): Promise<void> {
  for (const c of changes) {
    requireSession(session);
    switch (c.op) {
      case 'set':
        await exec('uci', 'set', { config: c.config, section: c.section, values: c.values });
        break;
      case 'unset':
        // rpcd answers notFound when none of the options is set: already unset, which is the goal
        if (c.options.length > 0) {
          await exec('uci', 'delete', { config: c.config, section: c.section, options: c.options }).catch((err: unknown) => {
            if (!(err instanceof UbusError && err.code === UbusStatus.notFound)) throw err;
          });
        }
        break;
      case 'add':
        await exec('uci', 'add', {
          config: c.config,
          type: c.type,
          values: c.values,
          ...(c.name === undefined ? {} : { name: c.name }),
        });
        break;
      case 'delete':
        await exec('uci', 'delete', { config: c.config, section: c.section });
        break;
      case 'order':
        await exec('uci', 'order', { config: c.config, sections: c.sections });
        break;
    }
  }
}

/** Apply staged changes with rollback armed. False when nothing was staged. */
export async function applyWithRollback(timeoutSeconds: number, options: CallOptions = {}): Promise<boolean> {
  try {
    // With no pending-changes editor, reads must see the restored values
    // even if the browser is gone when the timer fires.
    await exec('uci', 'apply', { rollback: true, timeout: timeoutSeconds, discard: true }, options);
    return true;
  } catch (err) {
    if (err instanceof UbusError && err.code === UbusStatus.noData) return false;
    throw err;
  }
}

/** Apply staged changes with no rollback, as LuCI's "Apply unchecked" does. */
export async function applyUnchecked(): Promise<boolean> {
  try {
    await exec('uci', 'apply', { rollback: false });
    return true;
  } catch (err) {
    if (err instanceof UbusError && err.code === UbusStatus.noData) return false;
    throw err;
  }
}

function affected(changes: readonly Change[]): string[] {
  return [...new Set(changes.map((c) => c.config))];
}

async function saveUnchecked(changes: readonly Change[], session: string): Promise<boolean> {
  await stage(changes, session);
  try {
    requireSession(session);
    return await applyUnchecked();
  } catch (err) {
    await discardEdits(affected(changes), session);
    throw err;
  }
}

/**
 * A save that moves the router (a new LAN address): staged and applied with
 * no rollback, since nothing at the old address could confirm it. The
 * router then reconnects the main network's devices so they get an address
 * in the new range (features/lan's hotplug).
 */
export async function applyMove(changes: readonly Change[], session = getSessionId()): Promise<void> {
  await saveUnchecked(changes, session);
}

/** Keep the applied changes (cancel the pending rollback). */
export function confirm(): Promise<void> {
  return exec('uci', 'confirm');
}

/** Undo the applied changes now rather than when the rollback timer runs out. */
export function rollback(): Promise<void> {
  return exec('uci', 'rollback');
}

const execResult = z.object({ code: z.number(), stdout: z.string().optional(), stderr: z.string().optional() }).loose();

async function checkRuleset(options: CallOptions): Promise<{ message: string; retry: boolean } | undefined> {
  const res = await call('file', 'exec', { command: '/sbin/fw4', params: ['check'] }, execResult, options);
  if (res.code === 0) return undefined;
  const lines = `${res.stderr ?? ''}\n${res.stdout ?? ''}`.split('\n').map((l) => l.trim());
  const at = lines.findIndex((l) => l.includes('Error:'));
  const error = lines[at]?.replace(/^.*?Error:\s*/, '');
  const message = error ?? lines.filter((l) => l !== '').at(-1) ?? tx('api', 'firewall.noDetails');
  // A reload can also remove the old table after fw4 decided to
  // delete it. The generic error by itself could be any missing rule.
  const retry =
    error?.startsWith("No such file or directory; did you mean flowtable 'ft' in table inet 'fw4'") === true ||
    (error === 'Could not process rule: No such file or directory' && lines[at + 1] === 'delete flowtable inet fw4 ft');
  return { message, retry };
}

/** Render and check the saved config without applying it. An interface or
 * the old flowtable can disappear between rendering and checking during
 * a VLAN change. Render once more for those specific errors.
 * If the second check can't run, keep the first error for rollback. */
export async function firewallError(until?: number): Promise<string | undefined> {
  const check = () =>
    until === undefined ? checkRuleset({ signal: AbortSignal.timeout(10_000) }) : whenReachable(checkRuleset, until);
  const fault = await check();
  if (fault?.retry !== true) return fault?.message;
  return (await check().catch(() => fault))?.message;
}

/** How long rpcd keeps a firewall change's rollback armed while nft checks it. */
const ROLLBACK_SECONDS = 60;
/** How much of that a save waits for a router it can't reach. */
const REACH_AGAIN_MS = 45_000;

/** `ask`, again every second until `until` while the router can't be reached. */
export async function whenReachable<T>(ask: (options: CallOptions) => Promise<T>, until: number): Promise<T> {
  for (;;) {
    // A fetch through an interface that's just moved can hang longer than
    // rpcd's rollback timer. Leave time for a new connection and a reply.
    const left = Math.ceil(until - performance.now());
    if (left <= 0) throw new UnreachableError(new Error('Rollback deadline'));
    try {
      return await ask({ signal: AbortSignal.timeout(Math.min(10_000, left)) });
    } catch (err) {
      if (!(err instanceof UnreachableError) || performance.now() + 1000 >= until) throw err;
      await new Promise((r) => setTimeout(r, 1000));
    }
  }
}

/** Finish the pending change, though the first tries may not get through. */
async function finishBy(method: 'confirm' | 'rollback', until: number, session: string): Promise<void> {
  let lost = false;
  await whenReachable(async (options) => {
    try {
      if (method === 'confirm') requireSession(session);
      await exec('uci', method, {}, { ...options, session });
    } catch (err) {
      // nothing left to do: a try whose answer was lost did it
      if (lost && performance.now() < until && err instanceof UbusError && err.code === UbusStatus.noData) return;
      lost ||= err instanceof UnreachableError;
      throw err;
    }
  }, until);
}

/** A firewall change nft wouldn't load: it was rolled back. */
export class FirewallRejectedError extends Error {
  readonly fault: string;

  constructor(fault: string) {
    super(tx('api', 'apply.firewallUndone', { fault }));
    this.name = 'FirewallRejectedError';
    this.fault = fault;
  }
}

/** A failed save must leave the original error visible, even if the
 * connection is down. stage() checks for any edits still left next time. */
async function discardEdits(configs: readonly string[], session: string): Promise<void> {
  const signal = AbortSignal.timeout(5000);
  await Promise.allSettled(configs.map((config) => exec('uci', 'revert', { config }, { signal, session })));
}

/** Stage, send the apply once, then verify and confirm within one deadline.
 * Waiting for the apply reply uses up part of rpcd's timer. */
export async function applyVerified(
  changes: readonly Change[],
  verify: (until: number) => Promise<void>,
  session = getSessionId(),
): Promise<boolean> {
  await stage(changes, session);
  const until = performance.now() + REACH_AGAIN_MS;
  let armed = false;
  try {
    requireSession(session);
    armed = await applyWithRollback(ROLLBACK_SECONDS, { signal: AbortSignal.timeout(REACH_AGAIN_MS) });
    if (!armed) return false;
    requireSession(session);
    await verify(until);
    await finishBy('confirm', until, session);
    return true;
  } catch (err) {
    let failure = err;
    if (armed) {
      // If contact was lost, rpcd still has its timer. Only say "undone"
      // when the rollback was acknowledged.
      try {
        await finishBy('rollback', until, session);
      } catch (undo) {
        if (err instanceof FirewallRejectedError) failure = undo;
      }
    }
    // Older rpcd versions ignore discard and stage the rejected edits
    // again. Also clean up an apply that failed before it took effect.
    await discardEdits(affected(changes), session);
    throw failure;
  }
}

/** Older images can lack the check altogether. A lost reply isn't a successful check. */
function missingCheck(err: unknown): boolean {
  return err instanceof UbusError && err.code === UbusStatus.methodNotFound;
}

/**
 * The save every settings page makes: stage the changes and apply them at
 * once, as LuCI's "Apply unchecked" does: no timer that undoes a change the
 * browser can't confirm, so a new Wi-Fi name or password stays however long
 * devices take to rejoin. A firewall change is the exception: it's applied
 * with rollback armed, and undone at once (FirewallRejectedError) if nft
 * won't load it, rather than kept for the next reload or boot to fail on;
 * otherwise it's kept straight away.
 */
export async function applyChanges(changes: readonly Change[], session = getSessionId()): Promise<{ nothingChanged: boolean }> {
  requireSession(session);
  // A firewall already failing its check isn't this change's doing.
  let check = changes.some((c) => c.config === 'firewall');
  let legacy = false;
  if (check) {
    try {
      check = (await firewallError()) === undefined;
    } catch (err) {
      if (!missingCheck(err)) throw err;
      legacy = true;
    }
  }
  if (!check) {
    return { nothingChanged: !(await saveUnchecked(changes, session)) };
  }
  const applied = await applyVerified(
    changes,
    async (until) => {
      // Adding the first subnet moves the main network onto a VLAN: the
      // browser on it can lose the router for some seconds.
      const fault = await firewallError(until).catch((err: unknown) => {
        if (legacy && missingCheck(err)) return undefined;
        throw err;
      });
      if (fault !== undefined) throw new FirewallRejectedError(fault);
    },
    session,
  );
  return { nothingChanged: !applied };
}

/** Drop everything this session has staged. */
export async function revertAll(configs: readonly string[]): Promise<void> {
  await Promise.all(configs.map((config) => exec('uci', 'revert', { config })));
}
