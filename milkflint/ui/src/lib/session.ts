// Login state. The router issues a session id (rpcd's ubus session, the same
// kind LuCI uses); it lives in sessionStorage, so it ends with the tab.
import { useSyncExternalStore } from 'react';
import { z } from 'zod';
import {
  call,
  callAnonymous,
  exec,
  getSessionId,
  NULL_SESSION,
  onSessionExpired,
  requireSession,
  SessionExpiredError,
  setSessionId,
} from './ubus';

const STORAGE_KEY = 'milkflint.session';
const loginId = z
  .string()
  .length(32)
  .refine((id) => id !== NULL_SESSION);

/**
 * The admin password earlier MilkFlint images gave a fresh install. A fresh
 * install now has none, as on OpenWrt; a router upgraded from one of those
 * images with its settings kept may still have this one.
 */
export const OLD_DEFAULT_PASSWORD = 'password';

/** The admin (root) password: none set (anyone can sign in), still the old default, or set. */
export type AdminPassword = 'none' | 'old-default' | 'set';

export type SessionState =
  | { status: 'anonymous'; reason?: 'expired' | 'logged-out' }
  | { status: 'authenticated'; id: string; username: string; adminPassword: AdminPassword };

function readStored(): SessionState {
  try {
    const raw = sessionStorage.getItem(STORAGE_KEY);
    if (raw !== null) {
      const parsed = z
        .object({
          id: loginId,
          username: z.string(),
          adminPassword: z.enum(['none', 'old-default', 'set']).default('set'),
        })
        .safeParse(JSON.parse(raw));
      if (parsed.success) return { status: 'authenticated', ...parsed.data };
    }
  } catch {
    // Storage blocked or corrupt: start logged out.
  }
  return { status: 'anonymous' };
}

let state: SessionState = readStored();
if (state.status === 'authenticated') setSessionId(state.id);
const listeners = new Set<() => void>();
const signedOutListeners = new Set<() => void>();

/** Called when a signed-in session ends (signed out or expired), before the page hears of it. */
export function onSignedOut(listener: () => void): () => void {
  signedOutListeners.add(listener);
  return () => signedOutListeners.delete(listener);
}

function update(next: SessionState): void {
  const ended = state.status === 'authenticated' && next.status === 'anonymous';
  state = next;
  setSessionId(next.status === 'authenticated' ? next.id : NULL_SESSION);
  try {
    if (next.status === 'authenticated') {
      sessionStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({ id: next.id, username: next.username, adminPassword: next.adminPassword }),
      );
    } else {
      sessionStorage.removeItem(STORAGE_KEY);
    }
  } catch {
    // Storage unavailable: the session just won't survive a reload.
  }
  if (ended) for (const listener of signedOutListeners) listener();
  for (const listener of listeners) listener();
}

onSessionExpired(() => {
  if (state.status === 'authenticated' && state.id === getSessionId()) {
    update({ status: 'anonymous', reason: 'expired' });
  } else {
    // The new session expired during its password check, before we saved it.
    setSessionId(state.status === 'authenticated' ? state.id : NULL_SESSION);
  }
});

const loginResult = z.object({
  ubus_rpc_session: loginId,
  data: z.object({ username: z.string() }).partial().optional(),
});

/** Throws UbusError (permission denied) for a wrong username or password. */
export async function login(username: string, password: string): Promise<void> {
  const previous = state;
  const previousId = getSessionId();
  const res = await callAnonymous('session', 'login', { username, password, timeout: 3600 }, loginResult);
  // A newer login followed by logout has the same anonymous id again.
  if (state !== previous || getSessionId() !== previousId) throw new SessionExpiredError();
  // While the account has no password the router takes any, so ask it.
  // A router without the call: an empty password is the likely sign.
  setSessionId(res.ubus_rpc_session);
  const set = await call('milkflint.adminpassword', 'status', {}, z.object({ set: z.boolean() })).then(
    (r) => r.set,
    () => password !== '',
  );
  requireSession(res.ubus_rpc_session);
  update({
    status: 'authenticated',
    id: res.ubus_rpc_session,
    username: res.data?.username ?? username,
    adminPassword: !set ? 'none' : password === OLD_DEFAULT_PASSWORD ? 'old-default' : 'set',
  });
}

/** After the admin password changes. */
export function setAdminPassword(adminPassword: AdminPassword): void {
  if (state.status === 'authenticated') update({ ...state, adminPassword });
}

export async function logout(): Promise<void> {
  const ending = getSessionId();
  // Also end any AdGuard Home router-login session: best-effort, and not waited for (the router
  // gives a hung AdGuard Home 2 s); keepalive lets it finish after the page moves on.
  void fetch('/cgi-bin/milkflint-adguardhome', {
    method: 'POST',
    credentials: 'same-origin',
    cache: 'no-store',
    keepalive: true,
    headers: { 'Content-Type': 'application/json' },
    body: '{"logout":true}',
  }).catch(() => undefined);
  try {
    await exec('session', 'destroy');
  } finally {
    // Another sign-out or expiry may already have allowed a fresh login.
    if (getSessionId() === ending) update({ status: 'anonymous', reason: 'logged-out' });
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Signed in now (for code outside React: the router's prefetch). */
export function signedIn(): boolean {
  return state.status === 'authenticated';
}

export function useSession(): SessionState {
  return useSyncExternalStore(subscribe, () => state);
}
