import { LocalizedError, msg } from '@/i18n/core';
import { getBoard, reboot } from '@/lib/api/system';
import { exec, getSessionId, routerHealth, SessionExpiredError, UbusError, UbusStatus } from '@/lib/ubus';

const sleep = (ms: number): Promise<void> => new Promise((r) => window.setTimeout(r, ms));

/** Download a configuration backup (OpenWrt's cgi-io, like LuCI). */
export async function downloadBackup(): Promise<Blob> {
  const res = await fetch('/cgi-bin/cgi-backup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ sessionid: getSessionId() }),
  });
  if (!res.ok) throw new LocalizedError(msg('backup-reset', 'api.status', { status: String(res.status) }));
  const archive = await res.blob();
  // A redirect to a login page can also finish with a successful HTTP status.
  const [first, second, method] = new Uint8Array(await archive.slice(0, 3).arrayBuffer());
  if (first !== 0x1f || second !== 0x8b || method !== 8) throw new LocalizedError(msg('backup-reset', 'api.noArchive'));
  return archive;
}

/** Letters of the router's name in a backup's. */
const NAME_LETTERS = 50;
/** How long a backup that's here waits for the router's name, in ms. */
const NAME_WAIT = 2000;

/**
 * The backup's file name, mf-<the router's name>-backup-<date>.tar.gz, so
 * that those of several routers can share a folder. The date is the browser's.
 */
export function backupName(router: string | undefined, now: Date): string {
  // what a file name can't have on some computer becomes a hyphen
  const safe = (router ?? '').replace(/[^\p{L}\p{N}._-]+/gu, '-');
  // and a long one is cut, by letters: a name has 255 bytes, and a letter up to four
  const name = Array.from(safe)
    .slice(0, NAME_LETTERS)
    .join('')
    .replace(/^[.-]+|[.-]+$/g, '');
  const date = [now.getFullYear(), now.getMonth() + 1, now.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
  return `${['mf', name, 'backup', date].filter((part) => part !== '').join('-')}.tar.gz`;
}

/** Download a backup and hand it to the browser under backupName's name. */
export async function saveBackup(): Promise<void> {
  const name = getBoard().then(
    (b) => b.hostname,
    () => undefined,
  );
  const archive = await downloadBackup();
  // a name that doesn't come isn't worth the backup
  const router = await Promise.race([name, sleep(NAME_WAIT).then(() => undefined)]);
  const url = URL.createObjectURL(archive);
  try {
    const a = document.createElement('a');
    a.href = url;
    a.download = backupName(router, new Date());
    a.click();
  } finally {
    URL.revokeObjectURL(url);
  }
}

/**
 * Erase all settings and restart. The router replies first, then resets
 * (milkflint.maintenance in this feature's rpcd plugin).
 */
export function factoryReset(): Promise<void> {
  return exec('milkflint.maintenance', 'factory_reset');
}

const refusals: ReadonlySet<number> = new Set([
  UbusStatus.invalidCommand,
  UbusStatus.invalidArgument,
  UbusStatus.methodNotFound,
  UbusStatus.notFound,
  UbusStatus.permissionDenied,
  UbusStatus.notSupported,
]);

/**
 * Ask for a restart or a factory reset. Only an explicit refusal fails, and
 * leaves the controls for another try: a router on its way down can also
 * drop the connection, answer with an error or leave the call unanswered.
 */
export async function askToRestart(what: 'restart' | 'reset'): Promise<void> {
  try {
    await (what === 'restart' ? reboot() : factoryReset());
  } catch (error) {
    if (error instanceof SessionExpiredError || (error instanceof UbusError && refusals.has(error.code))) throw error;
  }
}

/** Where a restart has got to, as seen from the browser. */
export type RestartPhase = 'starting' | 'offline' | 'back';

/**
 * Follow the router through a restart, then reload the page. It checks the
 * router every 2 s: it's back once it answers but no longer knows this
 * page's login (sessions don't survive a restart), so a check that lands
 * before it has gone down can't reload into the old firmware. If it still
 * knows the login after `giveUpMs` it never restarted: the page reloads
 * anyway and can say so, unless `here` says that the user has gone on to
 * another one. `signal` ends the wait without a reload (the router said it
 * won't restart after all).
 */
export async function waitForRouterAndReload(
  onPhase?: (phase: RestartPhase) => void,
  giveUpMs = 240_000,
  signal?: AbortSignal,
  here: () => boolean = () => true,
): Promise<never> {
  const session = getSessionId();
  const start = Date.now();
  let offline = false;
  for (;;) {
    await sleep(2000);
    signal?.throwIfAborted();
    const health = await routerHealth(session, 3000);
    signal?.throwIfAborted();
    if (health === 'restarted') break;
    if (health === 'down') {
      if (!offline) onPhase?.('offline');
      offline = true;
      continue;
    }
    // it only missed a beat: still the router this page signed in to
    if (offline) onPhase?.('starting');
    offline = false;
    if (Date.now() - start > giveUpMs) {
      if (!here()) throw new DOMException('Nobody is waiting for it', 'AbortError');
      break;
    }
  }
  onPhase?.('back');
  await sleep(1000);
  signal?.throwIfAborted();
  window.location.reload();
  return new Promise<never>(() => undefined);
}
