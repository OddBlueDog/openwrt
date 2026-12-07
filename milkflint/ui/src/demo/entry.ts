// The demo's entry (`pnpm build:demo`): the real app, in front of a pretend
// router held in this tab (fake-router.ts). Every load starts over: what a
// visitor saved, and the theme they picked, go when they reload. Signed in
// from the start; signing out and in again takes any password.
import recordingUrl from '../../demo/recording.json?url';
import { FakeRouter, installFakeRouter } from './fake-router';
import { recordingSchema } from './recording';

const SESSION_KEY = 'milkflint.session';

for (const storage of [localStorage, sessionStorage]) {
  try {
    for (const key of Object.keys(storage)) if (key.startsWith('milkflint.')) storage.removeItem(key);
  } catch {
    // storage blocked: nothing kept anyway
  }
}
try {
  sessionStorage.setItem(
    SESSION_KEY,
    JSON.stringify({ id: 'de000000000000000000000000000000', username: 'root', adminPassword: 'set' }),
  );
} catch {
  // the sign-in page then: any password works
}

// LuCI and the router's other pages aren't in the demo: a link to one says so
// for a moment instead of leaving for a page that isn't there
let note: HTMLElement | undefined;
let hide: ReturnType<typeof setTimeout> | undefined;
document.addEventListener(
  'click',
  (event) => {
    const link = event.target instanceof Element ? event.target.closest('a[href^="/cgi-bin/"]') : null;
    if (link === null) return;
    event.preventDefault();
    if (note === undefined) {
      note = document.createElement('div');
      note.setAttribute('role', 'status');
      note.className =
        'fixed bottom-6 left-1/2 z-50 -translate-x-1/2 rounded-lg border bg-popover px-4 py-2 text-sm text-popover-foreground shadow-lg';
      document.body.append(note);
    }
    note.textContent = 'LuCI isn’t part of the demo: on a router, this opens its advanced settings.';
    note.hidden = false;
    clearTimeout(hide);
    hide = setTimeout(() => {
      if (note !== undefined) note.hidden = true;
    }, 4000);
  },
  true,
);

// the recording, a hashed file of its own next to the app's
const recording = recordingSchema.parse(await (await fetch(recordingUrl)).json());
installFakeRouter(new FakeRouter(recording));
await import('../main');
