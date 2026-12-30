import { tx } from '@/i18n/core';
import { formatLocale } from '@/i18n/intl';
// The process list's sums, filters, states and signal rules, kept apart from
// React so both the Processes sheet and the System -> Processes page share one
// source of truth and every rule is tested under node --test.
import type { Process, ProcessList, ProcessSignal } from '@/lib/api/processes';

/** Clock ticks a second in /proc (USER_HZ): fixed at 100 on Linux. */
export const CLOCK_TICKS = 100;
/** The kernel keeps a process's name (comm) to this many characters. */
const COMM_MAX = 15;

export interface ProcessRow {
  /** pid and start: a pid used again by a new process is a new row */
  key: string;
  p: Process;
  name: string;
  /** share of the whole processor since the reading before; undefined until there are two */
  cpu: number | undefined;
  /** share of the router's memory */
  memory: number;
}

export interface Snapshot {
  rows: ProcessRow[];
  /** the processor in use since the reading before; undefined on the first */
  cpu: number | undefined;
  /** memory in use (all but what's available), as a fraction 0..1 */
  memory: number;
  /** bytes of memory in use (total minus available) */
  memoryUsed: number;
  /** total bytes of RAM reported by /proc/meminfo */
  memoryTotal: number;
  cores: number;
  uptime: number;
  /** each process's name by pid, for "started by" */
  names: ReadonlyMap<number, string>;
}

export interface ProcessSummary {
  total: number;
  programs: number;
  kernel: number;
  running: number;
  waiting: number;
  zombies: number;
  threads: number;
  memoryUsed: number;
  memoryTotal: number;
}

const keyOf = (p: Process): string => `${String(p.pid)}:${String(p.start)}`;

/**
 * A program's own name. The kernel cuts names at 15 characters, so a longer
 * one comes from its command line: the program, or the script a shell runs
 * ("banip-service.s" is /bin/sh running banip-service.sh).
 */
export function displayName(p: Process): string {
  if (p.kernel || p.name.length < COMM_MAX) return p.name;
  for (const arg of p.cmd.split(' ').slice(0, 3)) {
    const base = arg.slice(arg.lastIndexOf('/') + 1);
    if (base.startsWith(p.name)) return base;
  }
  return p.name;
}

const clamp = (n: number): number => Math.max(0, Math.min(1, n));

/** The list as it stands, with each process's share of the processor between `prev` and `next`. */
export function snapshot(prev: ProcessList | undefined, next: ProcessList): Snapshot {
  const before = new Map(prev?.processes.map((p) => [keyOf(p), p]));
  const elapsed = prev === undefined ? 0 : next.cpu.total - prev.cpu.total;
  const prevUptimeTicks = (prev?.uptime ?? 0) * CLOCK_TICKS;
  const total = next.memory.total;
  const used = Math.max(0, total - next.memory.available);

  const rows = next.processes.map((p): ProcessRow => {
    const key = keyOf(p);
    let cpu: number | undefined;
    if (elapsed > 0) {
      const was = before.get(key);
      // one that started since the reading before: all its time is new
      if (was !== undefined) cpu = clamp((p.ticks - was.ticks) / elapsed);
      else if (p.start >= prevUptimeTicks) cpu = clamp(p.ticks / elapsed);
    }
    return { key, p, name: displayName(p), cpu, memory: total > 0 ? clamp(p.rss / total) : 0 };
  });

  return {
    rows,
    cpu: prev === undefined || elapsed <= 0 ? undefined : clamp(1 - (next.cpu.idle - prev.cpu.idle) / elapsed),
    memory: total > 0 ? clamp(used / total) : 0,
    memoryUsed: used,
    memoryTotal: total,
    cores: next.cores,
    uptime: next.uptime,
    names: new Map(next.processes.map((p) => [p.pid, displayName(p)])),
  };
}

/** Headline counts for a snapshot's answer strip. */
export function summarizeSnapshot(snap: Snapshot): ProcessSummary {
  let kernel = 0;
  let running = 0;
  let waiting = 0;
  let zombies = 0;
  let threads = 0;
  for (const { p } of snap.rows) {
    if (p.kernel) kernel++;
    if (p.state === 'R') running++;
    else if (p.state === 'D') waiting++;
    else if (p.state === 'Z') zombies++;
    threads += p.threads;
  }
  return {
    total: snap.rows.length,
    programs: snap.rows.length - kernel,
    kernel,
    running,
    waiting,
    zombies,
    threads,
    memoryUsed: snap.memoryUsed,
    memoryTotal: snap.memoryTotal,
  };
}

export type ProcessView = 'all' | 'programs' | 'kernel';

export const PROCESS_VIEW_OPTIONS: readonly { value: ProcessView; label: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('components', 'processes.view.all');
    },
  },
  {
    value: 'programs',
    get label(): string {
      return tx('components', 'processes.view.programs');
    },
  },
  {
    value: 'kernel',
    get label(): string {
      return tx('components', 'processes.view.kernel');
    },
  },
];

export type ProcessStateFilter = 'all' | 'running' | 'sleeping' | 'waiting' | 'stopped';

export const PROCESS_STATE_OPTIONS: readonly { value: ProcessStateFilter; label: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('components', 'model.allStates');
    },
  },
  {
    value: 'running',
    get label(): string {
      return tx('components', 'processes.state.running');
    },
  },
  {
    value: 'sleeping',
    get label(): string {
      return tx('components', 'model.sleepingIdle');
    },
  },
  {
    value: 'waiting',
    get label(): string {
      return tx('components', 'model.waitingOnDevice');
    },
  },
  {
    value: 'stopped',
    get label(): string {
      return tx('components', 'model.stoppedZombie');
    },
  },
];

function matchesState(state: string, filter: ProcessStateFilter): boolean {
  switch (filter) {
    case 'all':
      return true;
    case 'running':
      return state === 'R';
    case 'sleeping':
      return state === 'S' || state === 'I';
    case 'waiting':
      return state === 'D';
    case 'stopped':
      return state === 'T' || state === 't' || state === 'Z' || state === 'X';
  }
}

/** The first comparison that tells two rows apart. */
const first = (...order: number[]): number => order.find((n) => n !== 0) ?? 0;
const words = (a: string, b: string): number => a.localeCompare(b, formatLocale(), { sensitivity: 'base' });

/**
 * The rows in view: by kind, optional state and a few typed letters of a name,
 * command, user or pid; the biggest in memory first, then by name and pid. The
 * table's sort keeps that order among rows it can't tell apart: idle
 * processes under CPU go by memory, and kernel threads (which hold none)
 * under Memory by name.
 */
export function shownRows(
  rows: readonly ProcessRow[],
  view: ProcessView,
  query: string,
  state: ProcessStateFilter = 'all',
): ProcessRow[] {
  const q = query.trim().toLowerCase();
  return rows
    .filter(
      (r) =>
        (view === 'all' || (view === 'kernel') === r.p.kernel) &&
        matchesState(r.p.state, state) &&
        (q === '' ||
          r.name.toLowerCase().includes(q) ||
          r.p.cmd.toLowerCase().includes(q) ||
          r.p.user.toLowerCase().includes(q) ||
          String(r.p.pid) === q),
    )
    .sort((a, b) => first(b.p.rss - a.p.rss, words(a.name, b.name), a.p.pid - b.p.pid));
}

/** A share of the processor or memory: tenths below 10 %, so small ones still show. */
export function formatShare(fraction: number): string {
  const pct = fraction * 100;
  if (pct === 0) return '0%';
  if (pct < 0.1) return '<0.1%';
  return `${pct < 10 ? pct.toFixed(1) : pct.toFixed(0)}%`;
}

const states: Readonly<Record<string, string>> = {
  get R(): string {
    return tx('components', 'processes.state.running');
  },
  get S(): string {
    return tx('components', 'processes.state.sleeping');
  },
  get D(): string {
    return tx('components', 'processes.state.waiting');
  },
  get I(): string {
    return tx('components', 'processes.state.idle');
  },
  get Z(): string {
    return tx('components', 'processes.state.zombie');
  },
  get T(): string {
    return tx('components', 'processes.state.stopped');
  },
  get t(): string {
    return tx('components', 'processes.state.traced');
  },
  get X(): string {
    return tx('components', 'processes.state.ending');
  },
};

const shortStates: Readonly<Record<string, string>> = {
  get R(): string {
    return tx('components', 'processes.state.running');
  },
  get S(): string {
    return tx('components', 'processes.state.sleeping');
  },
  get D(): string {
    return tx('components', 'model.waiting');
  },
  get I(): string {
    return tx('components', 'processes.state.idle');
  },
  get Z(): string {
    return tx('components', 'model.zombie');
  },
  get T(): string {
    return tx('components', 'processes.state.stopped');
  },
  get t(): string {
    return tx('components', 'model.traced');
  },
  get X(): string {
    return tx('components', 'processes.state.ending');
  },
};

/** proc(5)'s state letter in words, with the letter as top shows it. */
export function stateLabel(state: string): string {
  const text = states[state];
  return text === undefined ? state : `${text} (${state})`;
}

/** Short label for the table's State column. */
export function stateShort(state: string): string {
  return shortStates[state] ?? state;
}

export type StateTone = 'info' | 'warning' | 'destructive' | 'quiet';

/** Visual emphasis for notable process states; sleeping and idle stay quiet. */
export function stateTone(state: string): StateTone {
  if (state === 'R') return 'info';
  if (state === 'D' || state === 'T' || state === 't') return 'warning';
  if (state === 'Z' || state === 'X') return 'destructive';
  return 'quiet';
}

export interface SignalMeta {
  label: string;
  short: string;
  unix: string;
  description: string;
  destructive: boolean;
}

export const SIGNAL_INFO: Readonly<Record<ProcessSignal, SignalMeta>> = {
  HUP: {
    get label(): string {
      return tx('components', 'model.hangUp');
    },
    short: 'HUP',
    unix: 'SIGHUP',
    get description(): string {
      return tx('components', 'model.asksTheProcessToReloadItsConfiguration');
    },
    destructive: false,
  },
  TERM: {
    get label(): string {
      return tx('components', 'model.terminate');
    },
    get short(): string {
      return tx('components', 'model.term');
    },
    unix: 'SIGTERM',
    get description(): string {
      return tx('components', 'model.asksTheProcessToStopCleanlySo');
    },
    destructive: false,
  },
  KILL: {
    get label(): string {
      return tx('components', 'model.kill');
    },
    get short(): string {
      return tx('components', 'model.kill');
    },
    unix: 'SIGKILL',
    get description(): string {
      return tx('components', 'model.forcesTheKernelToStopTheProcess');
    },
    destructive: true,
  },
};

/** Only user-space processes other than init (PID 1) can take signals. */
export function canSignalProcess(p: Process): boolean {
  return !p.kernel && p.pid > 1;
}

const criticalProcesses: Readonly<Record<string, string>> = {
  get procd(): string {
    return tx('components', 'model.pID1ManagesEveryServiceOnThe');
  },
  get ubusd(): string {
    return tx('components', 'model.everyUbusServiceThisWebInterfaceAnd');
  },
  get rpcd(): string {
    return tx('components', 'model.thisWebInterfaceAndLuCIStopAnswering');
  },
  get uhttpd(): string {
    return tx('components', 'model.thisWebInterfaceAndLuCIDisconnectUntil');
  },
  get netifd(): string {
    return tx('components', 'model.everyNetworkInterfaceInternetLANBridgesVPNs');
  },
  get dnsmasq(): string {
    return tx('components', 'model.devicesStopGettingDHCPLeasesAndDNS');
  },
  get odhcpd(): string {
    return tx('components', 'model.devicesStopGettingIPv6AddressesAndRouter');
  },
  get hostapd(): string {
    return tx('components', 'model.wiFiAccessPointsGoDown');
  },
  get wpad(): string {
    return tx('components', 'model.wiFiGoesDown');
  },
  get wpa_supplicant(): string {
    return tx('components', 'model.wirelessClientOrMeshLinksDrop');
  },
  get dropbear(): string {
    return tx('components', 'model.sSHStopsAcceptingNewConnections');
  },
  get logd(): string {
    return tx('components', 'model.systemLoggingStopsUntilItRestarts');
  },
  get urngd(): string {
    return tx('components', 'model.kernelEntropyGatheringStops');
  },
  get adguardhome(): string {
    return tx('components', 'model.dNSFilteringPausesWhileAdGuardHomeRestarts');
  },
};

/** Plain-English consequence for signalling a core router daemon, or undefined for ordinary processes. */
export function processConsequence(name: string): string | undefined {
  return criticalProcesses[name.toLowerCase()];
}

/** Always confirm SIGKILL, and confirm any signal to a core router daemon. */
export function needsSignalConfirmation(p: Process, name: string, signal: ProcessSignal): boolean {
  if (!canSignalProcess(p)) return false;
  return signal === 'KILL' || processConsequence(name) !== undefined;
}
