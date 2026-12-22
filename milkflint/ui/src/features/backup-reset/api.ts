import { exec, getSessionId, routerHealth } from '@/lib/ubus';

/** Download a configuration backup (OpenWrt's cgi-io, like LuCI). */
export async function downloadBackup(): Promise<Blob> {
  const res = await fetch('/cgi-bin/cgi-backup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ sessionid: getSessionId() }),
  });
  if (!res.ok) throw new Error(`The router answered ${String(res.status)}.`);
  return res.blob();
}

/** Download a backup and hand it to the browser as router-backup-<date>.tar.gz. */
export async function saveBackup(): Promise<void> {
  const url = URL.createObjectURL(await downloadBackup());
  const a = document.createElement('a');
  a.href = url;
  a.download = `router-backup-${new Date().toISOString().slice(0, 10)}.tar.gz`;
  a.click();
  URL.revokeObjectURL(url);
}

/**
 * Erase all settings and restart. The router replies first, then resets
 * (milkflint.maintenance in this feature's rpcd plugin).
 */
export function factoryReset(): Promise<void> {
  return exec('milkflint.maintenance', 'factory_reset');
}

/** Where a restart has got to, as seen from the browser. */
export type RestartPhase = 'starting' | 'offline' | 'back';

const sleep = (ms: number): Promise<void> => new Promise((r) => window.setTimeout(r, ms));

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
  window.location.reload();
  return new Promise<never>(() => undefined);
}
