// A pretend router for the Upgrade and Packages pages' tests: it answers
// milkflint.upgrade from what the test set, and writes down what it was
// asked to do. Every answer goes through the real reply's schema, and every
// request through its arguments', so a drift from the router fails the test.
import { vi } from 'vitest';
import type { RestartPhase } from '@/features/backup-reset/api';
import type { PackageStatus } from '@/features/packages/api';
import type { OwnFiles, Releases, Status } from '@/features/upgrade/model';
import { UnreachableError } from '@/lib/ubus';
import { milkflintSchemas } from '@/lib/ubus-schema.generated';
import { room, status } from '../upgrade-fixtures';

type Method = keyof (typeof milkflintSchemas)['milkflint.upgrade'];
type Act = Exclude<Method, 'status' | 'changes' | 'files' | 'package_status'>;

const YES = { started: true, error: null };
const NO_FILES: OwnFiles = { known: true, problem: null, files: [], more: 0, room: room(100_000_000) };

export const router = {
  status: status(),
  packages: {} as PackageStatus,
  releases: { newest: null, problem: null } as Releases,
  /** The user's own files; a promise that never ends: still looking; an error: no answer. */
  files: NO_FILES as OwnFiles | Promise<OwnFiles> | Error,
  /** How often they were looked for. */
  scans: 0,
  /** What it was asked to do, in order. */
  asked: [] as [Act, unknown][],
  /** What doing it changes, and its answer when that isn't yes. */
  on: {} as Partial<Record<Act, () => unknown>>,
  /** The connection to it is gone. */
  away: false,
  /** What was asked of it then, and never arrived. */
  lost: [] as string[],
  /** How often it was asked where the upgrade stands. */
  looks: 0,
  /** How long an answer takes, in ms. */
  takes: 0,
};

export function reset(): void {
  router.status = status();
  router.releases = { newest: null, problem: null };
  router.packages = {
    known: true,
    added: [],
    missing: [],
    luci: false,
    installing: false,
    progress: { busy: false, current: null, error: null, failed: [] },
    error: null,
  };
  router.files = NO_FILES;
  router.scans = 0;
  router.asked = [];
  router.on = {};
  router.away = false;
  router.lost = [];
  router.looks = 0;
  router.takes = 0;
  restart.waits = [];
}

/** The names of what it was asked to do. */
export const asked = (): string[] => router.asked.map(([method]) => method);

/** Sets the status the page reads next; it asks again by itself. */
export function now(next: Status): void {
  router.status = next;
}

function reply(method: Exclude<Method, 'files'>, args: unknown): unknown {
  if (method === 'status') {
    router.looks += 1;
    return router.status;
  }
  if (method === 'package_status') return router.packages;
  if (method === 'changes') return { packages: [{ name: 'dnsmasq', now: '2.91', next: '2.92' }] };
  router.asked.push([method, args]);
  const answer = router.on[method]?.();
  if (method === 'releases') return router.releases;
  return answer ?? (['cancel', 'discard', 'dismiss', 'forget', 'remember'].includes(method) ? { done: true } : YES);
}

/** In place of lib/ubus.ts's call. */
export function call(
  object: string,
  method: string,
  args: unknown,
  schema?: { parse: (v: unknown) => unknown },
): Promise<unknown> {
  if (router.away) {
    router.lost.push(method);
    return Promise.reject(new UnreachableError(new TypeError('Failed to fetch')));
  }
  if (object === 'milkflint.upgrade') {
    const entry = milkflintSchemas[object][method as Method];
    if (method === 'files') {
      router.scans += 1;
      const { files } = router;
      if (files instanceof Error) return Promise.reject(files);
      return Promise.resolve(files).then((all) => entry.reply.parse(all));
    }
    const answer = entry.reply.parse(reply(method as Exclude<Method, 'files'>, entry.args.parse(args)));
    return router.takes === 0 ? Promise.resolve(answer) : new Promise((done) => setTimeout(done, router.takes, answer));
  }
  if (object === 'system') {
    const board = {
      hostname: 'router',
      model: 'GL.iNet GL-MT6000',
      kernel: '6.12.120',
      release: { distribution: 'MilkFlint', version: '1.0.0b9' },
    };
    const info = {
      uptime: 60,
      localtime: 0,
      load: [0, 0, 0],
      memory: { total: 1, free: 1, shared: 0, buffered: 0, available: 1, cached: 0 },
    };
    return Promise.resolve(schema?.parse(method === 'board' ? board : info));
  }
  return Promise.reject(new Error(`Unexpected ${object}.${method}`));
}

/** In place of waiting for the restart, which ends in a reload: the waits begun, for the test to go on with. */
export const restart = {
  waits: [] as { onPhase: (phase: RestartPhase) => void; signal: AbortSignal; here: () => boolean }[],
  waitForRouterAndReload: (
    onPhase: (phase: RestartPhase) => void,
    _giveUpMs: undefined,
    signal: AbortSignal,
    here: () => boolean,
  ): Promise<never> => {
    restart.waits.push({ onPhase, signal, here });
    return new Promise(() => undefined);
  },
};

export const uploads = {
  /** what the page sent, by name */
  names: [] as string[],
  /** how the next one goes; a promise that never ends: still sending */
  next: (): Promise<void> => Promise.resolve(),
  uploadImage: vi.fn((file: File, onProgress: (fraction: number) => void, signal?: AbortSignal): Promise<void> => {
    uploads.names.push(file.name);
    onProgress(0.42);
    return Promise.race([
      uploads.next(),
      new Promise<never>((_, reject) => {
        signal?.addEventListener('abort', () => {
          reject(new DOMException('Stopped', 'AbortError'));
        });
      }),
    ]);
  }),
};
