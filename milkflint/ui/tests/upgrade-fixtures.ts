// The router's answers about an upgrade, for the Upgrade page's tests: a
// newer release with a few added packages, one of each kind.
import type {
  Image,
  LastUpgrade,
  OwnFile,
  OwnFiles,
  Plan,
  PlanPackage,
  Status,
  Transfer,
} from '../src/features/upgrade/model.ts';

const NOW = { distribution: 'MilkFlint', version: '1.0.0b9', revision: 'r33513-2781973f34', kernel: '6.12.120' };

export const image = (change: Partial<Image> = {}): Image => ({
  name: 'milkflint-1.0.0b10-r33620-5e01c8aa12-mediatek-filogic-glinet_gl-mt6000-squashfs-sysupgrade.bin',
  size: 39_000_000,
  sha256: 'ab'.repeat(32),
  published: false,
  valid: true,
  forceable: true,
  allow_backup: true,
  failed: [],
  output: '',
  firmware: { distribution: 'MilkFlint', version: '1.0.0b10', revision: 'r33620-5e01c8aa12', kernel: '6.12.121' },
  direction: 'newer',
  carries: true,
  ...change,
});

export const pkg = (name: string, change: Partial<PlanPackage> = {}): PlanPackage => ({
  name,
  now: '1.0-r1',
  next: '1.1-r1',
  state: 'ready',
  reason: null,
  detail: null,
  ask: null,
  service_off: false,
  needs: [],
  dropped: false,
  ...change,
});

export const plan = (change: Partial<Plan> = {}): Plan => ({
  packages: [
    pkg('htop', { needs: [0] }),
    pkg('kmod-old', { state: 'unavailable', reason: 'kernel', next: null }),
    pkg('mosquitto', { needs: [1, 2], service_off: true }),
    pkg('nano', { state: 'included' }),
    pkg('rsync', { needs: [2, 3] }),
    pkg('tagged', { needs: [4], ask: 'feed' }),
  ],
  files: [
    { name: 'htop', version: '1.1-r1', size: 100_000, installed: 300_000 },
    { name: 'mosquitto', version: '1.1-r1', size: 200_000, installed: 400_000 },
    { name: 'libshared', version: '1.1-r1', size: 50_000, installed: 150_000 },
    { name: 'rsync', version: '1.1-r1', size: 300_000, installed: 700_000 },
    { name: 'tagged', version: '1.1-r1', size: 10_000, installed: 20_000 },
  ],
  unread: [],
  room: { memory: 10_000_000, storage: 50_000_000 },
  ...change,
});

export const own = (path: string, change: Partial<OwnFile> = {}): OwnFile => ({
  path,
  kind: 'file',
  target: null,
  files: 1,
  size: 1000,
  scheduled: false,
  replaces: false,
  cant: null,
  ...change,
});

/** As much for everything. */
export const room = (bytes: number): OwnFiles['room'] => ({ now: bytes, start: bytes, storage: bytes });

/** A script a scheduled task runs, one it doesn't, SSH keys, and a folder too big to come along. */
export const ownFiles = (change: Partial<OwnFiles> = {}): OwnFiles => ({
  known: true,
  problem: null,
  files: [
    own('/bin/backup.sh', { scheduled: true }),
    own('/bin/other.sh'),
    own('/opt/docker', { kind: 'folder', files: 2000, size: 900_000_000, cant: 'many' }),
    own('/root/.ssh', { kind: 'folder', files: 2, size: 1100 }),
  ],
  more: 0,
  room: room(3000),
  ...change,
});

type Load = Transfer['packages'][number]['state'];

/** A download of `packages`, each in its state; a failed one has a reason. */
export const transfer = (packages: Record<string, Load>, change: Partial<Transfer> = {}): Transfer => ({
  version: null,
  received: 100_000,
  total: 650_000,
  packages: Object.entries(packages).map(([name, state]) => ({
    name,
    state,
    reason: state === 'failed' ? ('download' as const) : null,
    detail: state === 'failed' ? 'wget: network error' : null,
  })),
  ...change,
});

export const status = (change: Partial<Status> = {}): Status => ({
  stage: 'empty',
  now: NOW,
  image: null,
  plan: null,
  transfer: null,
  problem: null,
  last: null,
  installing: false,
  retry: { busy: false, current: null, error: null, failed: [] },
  ...change,
});

/** An image that has been looked at, with its packages. */
export const ready = (change: Partial<Status> = {}): Status =>
  status({ stage: 'ready', image: image(), plan: plan(), ...change });

type Outcome = LastUpgrade['packages'][number]['state'];

export const last = (packages: Record<string, Outcome>, change: Partial<LastUpgrade> = {}): LastUpgrade => ({
  from: '1.0.0b9',
  finished: true,
  seen: false,
  runs: 1,
  packages: Object.entries(packages).map(([name, state]) => ({
    name,
    state,
    reason: state === 'failed' ? ('space' as const) : null,
    tries: 1,
  })),
  later: [],
  off: [],
  ...change,
});
