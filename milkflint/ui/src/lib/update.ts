// A firmware update swaps the app's files under tabs that are still open. A
// fresh load is always right: the entry page loads the bundle manifest.json
// names, read past the browser's cache (scripts/stable-entry.ts). A tab that
// was open, though, keeps running the old build against the new firmware,
// and the pages it hasn't shown yet come from the browser's cache. So the
// running app asks which bundle the router names now, at the moments it could
// have changed under it (the tab shown again, a move to another page, the
// sign-in lost, as a restart ends it), and reloads when it isn't its own.
import { z } from 'zod';

const MANIFEST = '/milkflint/manifest.json';
/** The bundle this tab last reloaded for (sessionStorage): the same one again would be a loop. */
const RELOADED = 'milkflint.reloaded-for-build';
/** A check that got an answer isn't repeated sooner than this. */
const EVERY_MS = 5000;

const manifest = z.object({ js: z.string().min(1) });

const pathOf = (url: string): string => new URL(url, 'http://router.invalid/').pathname;

/**
 * What to do, from the bundle this page runs (its address), the one the
 * router names now (none: no answer) and the one this tab last reloaded for:
 * nothing, reload, or leave it (it reloaded for that bundle and still isn't
 * running it: something between it and the router answers with an old one).
 */
export function updateStep(
  running: string,
  latest: string | undefined,
  reloadedFor: string | null,
): 'current' | 'reload' | 'stuck' {
  if (latest === undefined || pathOf(latest) === pathOf(running)) return 'current';
  return reloadedFor === latest ? 'stuck' : 'reload';
}

async function latestBundle(): Promise<string | undefined> {
  try {
    const res = await fetch(MANIFEST, { cache: 'no-store', signal: AbortSignal.timeout(5000) });
    if (!res.ok) return undefined;
    const parsed = manifest.safeParse(await res.json());
    return parsed.success ? parsed.data.js : undefined;
  } catch {
    // the router is away (restarting, say): the next check asks again
    return undefined;
  }
}

let answered = 0;
let asking = false;

/** Reload the page if the router now serves another build than `running` (the entry bundle's address). */
export async function checkForUpdate(running: string): Promise<void> {
  if (asking || Date.now() - answered < EVERY_MS) return;
  asking = true;
  try {
    const latest = await latestBundle();
    if (latest === undefined) return;
    answered = Date.now();
    try {
      if (updateStep(running, latest, sessionStorage.getItem(RELOADED)) !== 'reload') return;
      sessionStorage.setItem(RELOADED, latest);
    } catch {
      // storage unavailable: don't risk a reload loop
      return;
    }
    window.location.reload();
  } finally {
    asking = false;
  }
}

/**
 * The entry page itself changes rarely, but the browser may keep the one it
 * has for days: fetch it past the cache, so the next load starts from this
 * build's.
 */
export function refreshEntryPage(): void {
  void fetch(window.location.pathname, { cache: 'reload' }).catch(() => undefined);
}
