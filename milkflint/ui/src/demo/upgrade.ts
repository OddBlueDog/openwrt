// The demo's firmware upgrade: a release one newer than the firmware the
// demo was recorded on, a few added packages with something to say about
// each, and the steps taking about as long as they do on a router. Install
// stops before it begins, as a router that couldn't start one does: there's
// nothing here to upgrade.
import { z } from 'zod';
import type { PackageStatus } from '@/features/packages/api';
import type { Firmware, OwnFiles, Plan, PlanPackage, Releases, Status, Transfer } from '@/features/upgrade/model';

const boardReply = z.tuple([
  z.literal(0),
  z.object({
    kernel: z.string(),
    release: z.object({ distribution: z.string(), version: z.string(), revision: z.string() }),
  }),
]);

const MB = 1024 * 1024;
const IMAGE_SIZE = 37.4 * MB;
/** ms */
const FETCH = 7000;
const LOOK = 1500;
const CHECK = 4000;
const PACKAGE = 1400;
const START = 2500;

/** "1.0.0b9" → "1.0.0b10" */
const after = (version: string): string => version.replace(/\d+$/, (n) => String(Number(n) + 1));

const ready = (name: string, now: string, next: string, file: number, change: Partial<PlanPackage> = {}): PlanPackage => ({
  name,
  now,
  next,
  state: 'ready',
  reason: null,
  detail: null,
  ask: null,
  service_off: false,
  needs: [file],
  dropped: false,
  ...change,
});

const PLAN: Plan = {
  packages: [
    ready('arp-scan', '1.10.0-r1', '1.10.0-r1', 0),
    ready('htop', '3.4.1-r1', '3.5.0-r1', 1),
    ready('kmod-usb-printer', '6.12.120-r1', '6.12.120-r1', 4, {
      next: null,
      state: 'unavailable',
      reason: 'not_in_feeds',
      needs: [],
    }),
    ready('mosquitto-nossl', '2.0.21-r1', '2.0.22-r1', 2, { service_off: true }),
    ready('nano', '8.6-r1', '8.7-r1', 0, { state: 'included', needs: [] }),
    ready('speedtest-go', '1.7.8-r1', '1.7.10-r1', 3, { ask: 'file' }),
  ],
  files: [
    { name: 'arp-scan', version: '1.10.0-r1', size: 0.4 * MB, installed: 1.3 * MB },
    { name: 'htop', version: '3.5.0-r1', size: 0.1 * MB, installed: 0.3 * MB },
    { name: 'mosquitto-nossl', version: '2.0.22-r1', size: 0.2 * MB, installed: 0.4 * MB },
    { name: 'speedtest-go', version: '1.7.10-r1', size: 3.1 * MB, installed: 9.4 * MB },
  ],
  unread: [],
  room: { memory: 180 * MB, storage: 5200 * MB },
};

const OWN_FILES: OwnFiles = {
  known: true,
  problem: null,
  files: [
    {
      path: '/root/backup.sh',
      kind: 'file',
      target: null,
      files: 1,
      size: 840,
      scheduled: true,
      replaces: false,
      cant: null,
    },
    {
      path: '/root/.ssh',
      kind: 'folder',
      target: null,
      files: 2,
      size: 1130,
      scheduled: false,
      replaces: false,
      cant: null,
    },
  ],
  more: 0,
  room: { now: 380 * MB, start: 430 * MB, storage: 5200 * MB },
};

const IDLE = { busy: false, current: null, error: null, failed: [] };

type Step =
  | { kind: 'empty' }
  | { kind: 'fetching' | 'checking'; since: number }
  | { kind: 'ready' }
  | { kind: 'downloading' | 'downloaded'; since: number; names: string[] }
  | { kind: 'starting'; since: number; names: string[] }
  | { kind: 'stopped'; names: string[] };

export class DemoUpgrade {
  private readonly now: Firmware;
  private readonly next: Firmware;
  private step: Step = { kind: 'empty' };
  /** the packages not to look for again */
  private readonly dropped = new Set<string>();

  /** `board`: the recorded answer of system.board */
  constructor(board: unknown) {
    const read = boardReply.safeParse(board);
    const [, { kernel, release }] = read.success
      ? read.data
      : [0, { kernel: '6.12.120', release: { distribution: 'MilkFlint', version: '1.0.0b1', revision: 'r1' } }];
    this.now = { ...release, kernel };
    this.next = { ...this.now, version: after(release.version), revision: null };
  }

  private names(args: Record<string, unknown>): string[] {
    const names = z.array(z.string()).safeParse(args['names']);
    return names.success ? names.data : [];
  }

  /** The router's answer `at` this moment; undefined for a method it hasn't got. */
  answer(method: string, args: Record<string, unknown>, at: number): unknown {
    this.move(at);
    const yes = { started: true, error: null };
    switch (method) {
      case 'status':
        return this.status(at);
      case 'changes':
        return {
          packages: [
            { name: 'dnsmasq-full', now: '2.91-r2', next: '2.92-r1' },
            { name: 'milkflint-daemon', now: this.now.version, next: this.next.version },
            { name: 'milkflint-ui', now: this.now.version, next: this.next.version },
            { name: 'nano', now: null, next: '8.7-r1' },
          ],
        };
      case 'files':
        return OWN_FILES;
      case 'releases':
        return {
          problem: null,
          newest: {
            version: this.next.version ?? '',
            published: new Date(at - 2 * 86_400_000).toISOString(),
            prerelease: true,
            size: IMAGE_SIZE,
            notes: 'https://github.com/OddBlueDog/openwrt/releases',
            direction: 'newer',
          },
        } satisfies Releases;
      case 'fetch':
        this.step = { kind: 'fetching', since: at };
        return yes;
      case 'check':
        this.step = { kind: 'checking', since: at };
        return yes;
      case 'download':
        this.step = { kind: 'downloading', since: at, names: this.names(args) };
        return yes;
      case 'cancel':
        this.step = { kind: this.step.kind === 'downloading' ? 'ready' : 'empty' };
        return { done: true };
      case 'start': {
        const names = 'names' in this.step ? this.step.names : [];
        this.step = { kind: 'starting', since: at, names };
        return yes;
      }
      case 'discard':
        this.step = { kind: 'empty' };
        return { done: true };
      case 'forget':
        for (const name of this.names(args)) this.dropped.add(name);
        return { done: true };
      case 'remember':
        for (const name of this.names(args)) this.dropped.delete(name);
        return { done: true };
      case 'dismiss':
        return { done: true };
      case 'package_status':
        return {
          known: true,
          added: PLAN.packages.map((p) => ({ name: p.name, version: p.now, reason: null })),
          missing: [],
          luci: false,
          installing: false,
          progress: IDLE,
          error: null,
        } satisfies PackageStatus;
      case 'restore_packages':
        return yes;
      default:
        return undefined;
    }
  }

  /** What has finished by now makes way for the next step. */
  private move(at: number): void {
    const { step } = this;
    if (step.kind === 'fetching' && at - step.since >= FETCH) this.step = { kind: 'checking', since: step.since + FETCH };
    else if (step.kind === 'checking' && at - step.since >= CHECK) this.step = { kind: 'ready' };
    else if (step.kind === 'downloading' && at - step.since >= PACKAGE * step.names.length)
      this.step = { ...step, kind: 'downloaded' };
    else if (step.kind === 'starting' && at - step.since >= START) this.step = { kind: 'stopped', names: step.names };
  }

  private status(at: number): Status {
    const { step } = this;
    const spent = 'since' in step ? at - step.since : 0;
    const status: Status = {
      stage: step.kind === 'stopped' ? (step.names.length > 0 ? 'downloaded' : 'ready') : step.kind,
      now: this.now,
      image: null,
      plan: null,
      transfer: null,
      problem: step.kind === 'stopped' ? { code: 'flash', detail: 'This is the demo: there’s no router here to upgrade.' } : null,
      last: null,
      installing: false,
      retry: IDLE,
    };
    if (step.kind === 'empty') return status;
    if (step.kind === 'fetching') {
      const received = Math.min(1, spent / FETCH) * IMAGE_SIZE;
      return { ...status, transfer: { version: this.next.version, received, total: IMAGE_SIZE, packages: [] } };
    }
    if (step.kind === 'checking' && spent < LOOK) return status;
    status.image = {
      name: `milkflint-${this.next.version ?? ''}-mediatek-filogic-glinet_gl-mt6000-squashfs-sysupgrade.bin`,
      size: IMAGE_SIZE,
      sha256: '7c1d9f0a4be25d83f61a0c97b3e8d2546f0b19ce7ad3582e94c6b071fd2a85e3',
      published: true,
      valid: true,
      forceable: true,
      allow_backup: true,
      failed: [],
      output: '',
      firmware: this.next,
      direction: 'newer',
      carries: true,
    };
    if (step.kind === 'checking') return status;
    status.plan = { ...PLAN, packages: PLAN.packages.map((p) => ({ ...p, dropped: this.dropped.has(p.name) })) };
    if ('names' in step && step.names.length > 0)
      status.transfer = this.transfer(step.names, step.kind === 'downloading' ? spent : Infinity);
    return status;
  }

  private transfer(names: readonly string[], spent: number): Transfer {
    const sizes = names.map((name) => PLAN.files.find((f) => f.name === name)?.size ?? 0);
    const part = (i: number): number => Math.max(0, Math.min(1, spent / PACKAGE - i));
    return {
      version: null,
      received: sizes.reduce((sum, size, i) => sum + size * part(i), 0),
      total: sizes.reduce((sum, size) => sum + size, 0),
      packages: names.map((name, i) => ({
        name,
        state: part(i) >= 1 ? 'done' : part(i) > 0 ? 'loading' : 'waiting',
        reason: null,
        detail: null,
      })),
    };
  }
}
