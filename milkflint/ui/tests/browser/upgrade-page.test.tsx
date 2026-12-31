// The Upgrade page from end to end, against a pretend router: getting an
// image, the report, the download and its failures, the last question, and
// how it went. Nothing is ever flashed: "start" only writes down what it was
// asked.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type * as RestartApi from '@/features/backup-reset/api';
import type * as UpgradeApi from '@/features/upgrade/api';
import type { Status } from '@/features/upgrade/model';
import { UpgradePage } from '@/features/upgrade/page';
import type * as Ubus from '@/lib/ubus';
import { UbusError, UbusStatus } from '@/lib/ubus';
import { image, last, own, ownFiles, pkg, plan, ready, room, status, transfer } from '../upgrade-fixtures';
import { renderWithProviders } from './render';
import { asked, now, reset, restart, router, uploads } from './upgrade-router';
import type * as Fake from './upgrade-router';

vi.mock('@/lib/ubus', async (original) => ({
  ...(await original<typeof Ubus>()),
  call: async (...args: Parameters<typeof Fake.call>) => (await import('./upgrade-router')).call(...args),
}));
vi.mock('@/features/backup-reset/api', async (original) => ({
  ...(await original<typeof RestartApi>()),
  waitForRouterAndReload: async (...args: Parameters<typeof restart.waitForRouterAndReload>) =>
    (await import('./upgrade-router')).restart.waitForRouterAndReload(...args),
}));
vi.mock('@/features/upgrade/api', async (original) => ({
  ...(await original<typeof UpgradeApi>()),
  uploadImage: async (...args: Parameters<typeof uploads.uploadImage>) =>
    (await import('./upgrade-router')).uploads.uploadImage(...args),
}));

const STARTED = 'milkflint.upgrade-started';

beforeEach(async () => {
  await page.viewport(1400, 1000);
  reset();
  uploads.names = [];
  uploads.next = () => Promise.resolve();
  sessionStorage.removeItem(STARTED);
});
afterEach(cleanup);

/** The page with the router at `at`: what opening or reloading it shows. */
async function open(at?: Status) {
  if (at !== undefined) now(at);
  return renderWithProviders(
    <TooltipProvider>
      <UpgradePage />
    </TooltipProvider>,
  );
}
type Screen = Awaited<ReturnType<typeof open>>;

const button = (screen: Screen, name: string | RegExp) => screen.getByRole('button', { name });
const title = (screen: Screen, name: string | RegExp) => screen.getByRole('heading', { level: 2, name });
const downloading = (states: Parameters<typeof transfer>[0]) => ready({ stage: 'downloading', transfer: transfer(states) });
const here = (names: string[]) =>
  ready({ stage: 'downloaded', transfer: transfer(Object.fromEntries(names.map((n) => [n, 'done' as const]))) });

/** What the router is asked for when nothing but the settings comes along, and what else does. */
const start = (change: Partial<UpgradeApi.Install> = {}): UpgradeApi.Install => ({
  keep: true,
  force: false,
  packages: false,
  files: [],
  image: image().sha256,
  names: [],
  ...change,
});
const chosen = (path: string, kind: UpgradeApi.Install['files'][number]['kind'] = 'file', target: string | null = null) => ({
  path,
  kind,
  target,
});
const starts = () => router.asked.filter(([method]) => method === 'start');
/** An image without packages to decide about. */
const bare = (change: Partial<Status> = {}) => ready({ plan: plan({ packages: [] }), ...change });

const NOT_KEPT = /^An upgrade doesn’t keep .* saved logs, data usage or AdGuard Home’s statistics\.$/;

test('from the newest release to the upgrade, a step at a time', async () => {
  router.releases = {
    problem: null,
    newest: {
      version: '1.0.0b10',
      published: '2026-12-20T10:00:00Z',
      prerelease: true,
      size: 39_000_000,
      notes: 'https://github.com/OddBlueDog/openwrt/releases/tag/milkflint-1.0.0b10',
      direction: 'newer',
    },
  };
  router.on.fetch = () => {
    now(status({ stage: 'fetching', transfer: { version: '1.0.0b10', received: 13_000_000, total: 39_000_000, packages: [] } }));
  };
  router.on.download = () => {
    now(downloading({ htop: 'done', mosquitto: 'loading', tagged: 'waiting' }));
  };
  router.on.start = () => {
    now({ ...router.status, stage: 'starting' });
  };
  const screen = await open();

  // GitHub is never asked by itself
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  await expect.element(screen.getByText('MilkFlint 1.0.0b9')).toBeVisible();
  expect(asked()).toEqual([]);
  await button(screen, 'Check for a new release').click();
  await expect.element(screen.getByText(/Pre-release · 20 December 2026/)).toBeVisible();
  await expect.element(screen.getByRole('link', { name: 'What’s new' })).toHaveAttribute('href', router.releases.newest?.notes);
  await expect.poll(asked).toEqual(['releases']);
  await button(screen, 'Download to the router').click();
  await expect.element(title(screen, 'Downloading the release')).toBeVisible();
  await expect.element(screen.getByText('12.4 MB of 37.2 MB')).toBeVisible();
  await expect.poll(() => router.asked.at(-1)).toEqual(['fetch', { version: '1.0.0b10' }]);

  // the image is known before its packages are
  now(status({ stage: 'checking', image: image({ published: true }) }));
  await expect.element(title(screen, 'Checking the image')).toBeVisible();
  await expect.element(screen.getByText('MilkFlint 1.0.0b10')).toBeVisible();
  await expect.element(screen.getByText('Newer')).toBeVisible();

  // the report: what's sensible is picked, the rest says why not
  now(ready({ image: image({ published: true }) }));
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.element(screen.getByText(/its signature and SHA-256 are right/)).toBeVisible();
  await expect.element(screen.getByRole('checkbox', { name: /htop/ })).toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /mosquitto.*stays off/ })).toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /tagged.*one software source/ })).not.toBeChecked();
  expect(screen.getByRole('checkbox', { name: /kmod-old|nano/ }).query()).toBeNull();
  await expect.element(screen.getByText('No build for the new firmware’s kernel (6.12.121).')).toBeVisible();
  await expect.element(screen.getByText('The new firmware already has nano.')).toBeVisible();
  await expect.element(screen.getByText('3 packages picked, 634.8 KB to download')).toBeVisible();
  // no files of the user's own, but the router's records go all the same
  await expect.element(screen.getByText(NOT_KEPT)).toBeVisible();
  expect(screen.getByRole('heading', { name: 'Your own files' }).query()).toBeNull();

  await screen.getByRole('checkbox', { name: /rsync/ }).click();
  await screen.getByRole('checkbox', { name: /tagged/ }).click();
  await button(screen, 'Download 3 packages').click();
  await expect.poll(() => router.asked.at(-1)).toEqual(['download', { names: ['htop', 'mosquitto', 'tagged'] }]);
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  await expect.element(screen.getByText('1 of 3 packages')).toBeVisible();
  await expect.element(screen.getByText(/carries on if you leave this page/)).toBeVisible();

  now(here(['htop', 'mosquitto', 'tagged']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog', { name: 'Install and keep your settings?' });
  await expect.element(dialog.getByText('3 packages come along')).toBeVisible();
  await expect.element(dialog.getByText('htop, mosquitto and tagged')).toBeVisible();
  await expect.element(dialog.getByText('2 packages you added won’t be there')).toBeVisible();
  await expect.element(dialog.getByText('kmod-old and rsync')).toBeVisible();
  await expect.element(dialog.getByRole('button', { name: 'Download a backup first' })).toBeVisible();
  expect(asked()).not.toContain('start');
  await dialog.getByRole('button', { name: 'Install and restart' }).click();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.element(title(screen, /don’t unplug the router/)).toHaveFocus();
  await expect.element(screen.getByRole('timer')).toBeVisible();
  await expect
    .poll(() => router.asked.at(-1))
    .toEqual(['start', start({ packages: true, names: ['htop', 'mosquitto', 'tagged'] })]);
  // the page a reload draws knows when it was pressed
  expect(Number(sessionStorage.getItem(STARTED))).toBeGreaterThan(0);
});

test('a reload finds every step where the router has it', async () => {
  const first = await open(downloading({ htop: 'done', rsync: 'loading' }));
  await expect.element(title(first, 'Downloading your packages')).toBeVisible();
  await first.unmount();
  const second = await open(here(['htop', 'rsync']));
  await expect.element(title(second, 'Ready to install')).toBeVisible();
  // the picks are the ones downloaded, not the first ones
  await button(second, 'Back to review').click();
  await expect.element(second.getByRole('checkbox', { name: /htop/ })).toBeChecked();
  await expect.element(second.getByRole('checkbox', { name: /mosquitto/ })).not.toBeChecked();
  await button(second, 'Continue').click();
  await expect.element(title(second, 'Ready to install')).toBeVisible();
  await second.unmount();
  // mid-upgrade: nothing to press, and nothing asked of it
  const third = await open({ ...here(['htop']), stage: 'starting' });
  await expect.element(title(third, /don’t unplug the router/)).toBeVisible();
  expect(button(third, /Install/).query()).toBeNull();
  expect(asked()).toEqual([]);
});

test('the connection lost mid-download: the last step stays, with a word about it, and goes on after', async () => {
  const screen = await open(downloading({ htop: 'done', rsync: 'loading' }));
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  router.away = true;
  await expect.element(screen.getByText('The router isn’t answering')).toBeVisible();
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  router.away = false;
  now(here(['htop', 'rsync']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  expect(screen.getByText('The router isn’t answering').query()).toBeNull();
});

test('a download that failed: why, then again, without it, or a change of mind', async () => {
  const screen = await open(ready({ transfer: transfer({ htop: 'done', rsync: 'failed' }) }));
  await expect.element(title(screen, '1 package couldn’t be downloaded')).toBeVisible();
  await expect.element(screen.getByText(/The download didn’t finish/)).toBeVisible();
  await expect.element(screen.getByText(/nothing has been installed or removed/)).toBeVisible();
  await screen.getByText('What the router said').click();
  await expect.element(screen.getByText('wget: network error')).toBeVisible();
  await button(screen, 'Try again').click();
  await expect.poll(() => router.asked.at(-1)).toEqual(['download', { names: ['htop', 'rsync'] }]);
  await button(screen, 'Change packages').click();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.element(screen.getByRole('checkbox', { name: /rsync/ })).toBeChecked();
  await expect.element(button(screen, 'Download 2 packages')).toBeEnabled();
});

test('going on without the one that failed goes on, even when it was picked by hand', async () => {
  const screen = await open(ready());
  await screen.getByRole('checkbox', { name: /tagged/ }).click();
  router.on.download = () => {
    now(ready({ transfer: transfer({ htop: 'done', mosquitto: 'done', rsync: 'done', tagged: 'failed' }) }));
  };
  await button(screen, 'Download 4 packages').click();
  await expect.element(title(screen, '1 package couldn’t be downloaded')).toBeVisible();
  router.on.download = () => {
    now(here(['htop', 'mosquitto', 'rsync']));
  };
  await button(screen, 'Go on without it').click();
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await button(screen, 'Back to review').click();
  await expect.element(screen.getByRole('checkbox', { name: /tagged/ })).not.toBeChecked();
});

test('when nothing could be downloaded, going on asks first and says what’s lost', async () => {
  const screen = await open(ready({ transfer: transfer({ htop: 'failed' }) }));
  await button(screen, 'Install without packages…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('5 packages you added won’t be there')).toBeVisible();
  await dialog.getByRole('button', { name: 'Install and restart' }).click();
  await expect.poll(() => router.asked).toEqual([['start', start()]]);
});

test('the user’s own files: those a task uses are ticked, the rest are a choice, and what’s lost is said', async () => {
  router.files = ownFiles({ more: 3 });
  const screen = await open(ready({ plan: plan({ packages: [] }) }));
  await expect.element(screen.getByRole('heading', { name: 'Your own files' })).toBeVisible();
  await expect.element(screen.getByRole('checkbox', { name: /backup\.sh.*A scheduled task uses it/ })).toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /other\.sh/ })).not.toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /docker.*can’t come along/ })).toBeDisabled();
  await expect.element(screen.getByText('3 more aren’t shown.')).toBeVisible();
  await expect.element(screen.getByText(NOT_KEPT)).toBeVisible();
  await screen.getByRole('checkbox', { name: /\/root\/\.ssh\/.*2 files/ }).click();
  // three don't fit
  await screen.getByRole('checkbox', { name: /other\.sh/ }).click();
  await expect.element(screen.getByText(/Tick fewer files/)).toBeVisible();
  await expect.element(button(screen, 'Install…')).toBeDisabled();
  await screen.getByRole('checkbox', { name: /other\.sh/ }).click();
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('/bin/backup.sh and /root/.ssh/')).toBeVisible();
  await expect.element(dialog.getByText('Your own files that won’t be there')).toBeVisible();
  await expect.element(dialog.getByText('/bin/other.sh and /opt/docker/')).toBeVisible();
  await expect.element(dialog.getByText('3 more aren’t shown.')).toBeVisible();
  await dialog.getByRole('button', { name: 'Install and restart' }).click();
  await expect
    .poll(() => router.asked)
    .toEqual([['start', start({ files: [chosen('/bin/backup.sh'), chosen('/root/.ssh', 'folder')] })]]);
});

test('files picked stay picked over the packages’ download', async () => {
  router.files = ownFiles({ room: room(10_000_000) });
  router.on.download = () => {
    now(here(['htop', 'mosquitto', 'rsync']));
  };
  const screen = await open(ready());
  await screen.getByRole('checkbox', { name: /backup\.sh/ }).click();
  await screen.getByRole('checkbox', { name: /other\.sh/ }).click();
  await button(screen, 'Download 3 packages').click();
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect
    .poll(() => router.asked.at(-1))
    .toEqual(['start', start({ packages: true, names: ['htop', 'mosquitto', 'rsync'], files: [chosen('/bin/other.sh')] })]);
});

test('erasing takes no files, and says which are lost', async () => {
  router.files = ownFiles({ files: [own('/bin/backup.sh', { scheduled: true })] });
  const screen = await open(ready({ plan: plan({ packages: [] }) }));
  await screen.getByRole('switch', { name: 'Keep settings' }).click();
  expect(screen.getByRole('heading', { name: 'Your own files' }).query()).toBeNull();
  expect(screen.getByText(NOT_KEPT).query()).toBeNull();
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('Your own files that won’t be there')).toBeVisible();
  await expect.element(dialog.getByText('/bin/backup.sh')).toBeVisible();
  await dialog.getByRole('button', { name: 'Erase and install' }).click();
  await expect.poll(() => router.asked).toEqual([['start', start({ keep: false })]]);
});

test('no upgrade before the files are known; when nobody can tell, it says so', async () => {
  let tell: (files: ReturnType<typeof ownFiles>) => void = () => undefined;
  router.files = new Promise((resolve) => {
    tell = resolve;
  });
  const screen = await open(ready({ plan: plan({ packages: [] }) }));
  await expect.element(screen.getByText('Looking for files of your own…')).toBeVisible();
  await expect.element(button(screen, 'Install…')).toBeDisabled();
  tell(ownFiles({ known: false, problem: { code: 'listing', detail: 'sysupgrade -l: no answer' }, files: [], room: room(0) }));
  await expect.element(screen.getByText(/couldn’t tell which files of your own/)).toBeVisible();
  await screen.getByText('What the router said').click();
  await expect.element(screen.getByText('sysupgrade -l: no answer')).toBeVisible();
  // it can be asked again
  const before = router.scans;
  await button(screen, 'Try again').click();
  await expect.poll(() => router.scans).toBe(before + 1);
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog').getByText('Your own files that won’t be there')).toBeVisible();
});

test('a file the router can’t keep is named, and the files are looked for again', async () => {
  router.files = ownFiles();
  router.on.start = () => {
    now(ready({ plan: plan({ packages: [] }), problem: { code: 'files', detail: '/bin/backup.sh' } }));
    router.files = ownFiles({ files: [own('/bin/new.sh')] });
    return { started: false, error: 'files' };
  };
  const screen = await open(ready({ plan: plan({ packages: [] }) }));
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(screen.getByText('Couldn’t keep those files')).toBeVisible();
  await expect.element(screen.getByRole('checkbox', { name: /new\.sh/ })).toBeVisible();
});

test('all that’s shown is ticked, and one more isn’t shown: the last question still says so', async () => {
  router.files = ownFiles({ files: [own('/bin/backup.sh', { scheduled: true })], more: 1 });
  const screen = await open(bare());
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('Your own files that won’t be there')).toBeVisible();
  await expect.element(dialog.getByText('1 more isn’t shown.')).toBeVisible();
  await expect.element(dialog.getByText(/^A backup you download now doesn’t have them yet/)).toBeVisible();
});

test('what each file is, and why one can’t come along', async () => {
  router.files = ownFiles({
    files: [
      own('/opt/key', { kind: 'link', target: '/srv/key' }),
      own('/srv/key'),
      own('/usr/bin/newtool', { replaces: true }),
      own('/etc/init.d/mine', { kind: 'service', files: 2 }),
      own('/srv/a <b>&\nc', { cant: 'name' }),
      own('/data', { kind: 'folder', cant: 'disk' }),
      own('/opt/docker', { kind: 'folder', cant: 'many' }),
      own('/srv/film', { cant: 'size' }),
    ],
    room: room(100_000),
  });
  const screen = await open(bare());
  const box = (name: RegExp) => screen.getByRole('checkbox', { name });
  await expect.element(box(/^\/srv\/a <b>&\s*c.*a name has a tab, a line break/)).toBeDisabled();
  await expect.element(box(/^\/data\/.*a disk is mounted in it/)).toBeDisabled();
  await expect.element(box(/^\/opt\/docker\/.*more than 2,000 files/)).toBeDisabled();
  await expect.element(box(/^\/srv\/film.*too big/)).toBeDisabled();
  await expect.element(box(/newtool.*The new firmware has its own file here/)).toBeEnabled();
  await expect.element(box(/^\/opt\/key.*A link to \/srv\/key$/)).toBeEnabled();
  // a link by itself leads nowhere
  await box(/^\/opt\/key/).click();
  await expect.element(box(/^\/opt\/key.*What it leads to isn’t ticked/)).toBeVisible();
  await box(/^\/srv\/key/).click();
  await expect.element(box(/^\/opt\/key.*A link to \/srv\/key$/)).toBeVisible();
  await box(/init\.d\/mine.*kept already, but not that it starts/).click();
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('/opt/key, /srv/key and /etc/init.d/mine (starting with the router)')).toBeVisible();
  await dialog.getByRole('button', { name: 'Install and restart' }).click();
  await expect
    .poll(starts)
    .toEqual([
      [
        'start',
        start({ files: [chosen('/opt/key', 'link', '/srv/key'), chosen('/srv/key'), chosen('/etc/init.d/mine', 'service')] }),
      ],
    ]);
});

test('files and packages that don’t fit together aren’t downloaded', async () => {
  router.files = ownFiles({ files: [own('/srv/a', { size: 300_000 })], room: room(700_000) });
  const screen = await open(ready());
  await expect.element(button(screen, 'Download 3 packages')).toBeEnabled();
  await screen.getByRole('checkbox', { name: /srv\/a/ }).click();
  await expect.element(screen.getByText(/^With the packages, that’s more than/)).toBeVisible();
  await expect.element(button(screen, 'Download 3 packages')).toBeDisabled();
  await screen.getByRole('checkbox', { name: /rsync/ }).click();
  await screen.getByRole('checkbox', { name: /mosquitto/ }).click();
  // with htop alone it's the storage that's left, and it does
  await expect.element(button(screen, 'Download 1 package')).toBeEnabled();
});

test('the files are looked at once more before the last question: one that has changed goes back to the list', async () => {
  const files = [own('/bin/backup.sh', { scheduled: true }), own('/srv/key'), own('/srv/mine', { kind: 'folder', files: 3 })];
  const [job, key, folder] = files as [(typeof files)[0], (typeof files)[0], (typeof files)[0]];
  for (const [change, says, left] of [
    [[job, own('/srv/key', { kind: 'folder' })], '/srv/key and /srv/mine/', ['/bin/backup.sh']],
    // too big by itself by now
    [[job, own('/srv/key', { cant: 'size' }), folder], '/srv/key', ['/bin/backup.sh', '/srv/mine/']],
    [[own('/bin/backup.sh', { scheduled: true, kind: 'folder' }), key, folder], '/bin/backup.sh', ['/srv/key', '/srv/mine/']],
  ] as const) {
    router.files = ownFiles({ files, room: room(10_000) });
    const screen = await open(bare());
    await screen.getByRole('checkbox', { name: /srv\/key/ }).click();
    await screen.getByRole('checkbox', { name: /srv\/mine/ }).click();
    // as it was: the question comes
    await button(screen, 'Install…').click();
    await expect.element(screen.getByRole('dialog').getByText('/bin/backup.sh, /srv/key and /srv/mine/')).toBeVisible();
    await button(screen, 'Cancel').click();
    await expect.poll(() => screen.getByRole('dialog').query()).toBeNull();
    router.files = ownFiles({ files: [...change], room: room(10_000) });
    await button(screen, 'Install…').click();
    await expect.element(screen.getByText('Some files you ticked have changed')).toBeVisible();
    await expect.element(screen.getByText(says, { exact: true }).first()).toBeVisible();
    expect(screen.getByRole('dialog').query()).toBeNull();
    // pressed once more, it goes on with what is still ticked: never with what the name is now
    await button(screen, 'Install…').click();
    await screen.getByRole('dialog').getByRole('button', { name: 'Install and restart' }).click();
    await expect.poll(() => starts().length).toBe(1);
    const [[, args] = []] = starts();
    expect((args as UpgradeApi.Install).files.map((f) => (f.kind === 'folder' ? `${f.path}/` : f.path))).toEqual(left);
    router.asked = [];
    sessionStorage.removeItem(STARTED);
    await screen.unmount();
  }
});

test('files that grew too big together stop before the last question', async () => {
  const files = [own('/srv/a'), own('/srv/b')];
  router.files = ownFiles({ files, room: room(5000) });
  const screen = await open(bare());
  await screen.getByRole('checkbox', { name: /srv\/a/ }).click();
  await screen.getByRole('checkbox', { name: /srv\/b/ }).click();
  // each still fits, together they don't any more
  router.files = ownFiles({ files: files.map((f) => ({ ...f, size: 4000 })), room: room(5000) });
  await button(screen, 'Install…').click();
  await expect.element(screen.getByText(/Tick fewer files/)).toBeVisible();
  await expect.element(button(screen, 'Install…')).toBeDisabled();
  expect(screen.getByRole('dialog').query()).toBeNull();
  await screen.getByRole('checkbox', { name: /srv\/b/ }).click();
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  expect(starts()).toEqual([]);
});

test('files that can’t be looked at again start nothing, and trying again does', async () => {
  router.files = ownFiles();
  const screen = await open(bare());
  await expect.element(screen.getByRole('checkbox', { name: /backup\.sh/ })).toBeChecked();
  router.files = new Error('no answer');
  await button(screen, 'Install…').click();
  await expect.element(screen.getByText(/couldn’t look at your own files again/)).toBeVisible();
  expect(screen.getByRole('dialog').query()).toBeNull();
  // what was picked is still there to see
  await expect.element(screen.getByRole('checkbox', { name: /backup\.sh/ })).toBeChecked();
  router.files = ownFiles();
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  expect(screen.getByText(/couldn’t look at your own files again/).query()).toBeNull();
});

test('files that can’t be looked at at all are nobody’s to lose without a word', async () => {
  router.files = new Error('no answer');
  const screen = await open(bare());
  await expect.element(screen.getByText(/couldn’t tell which files of your own/)).toBeVisible();
  await screen.getByText('What the router said').click();
  await expect.element(screen.getByText('no answer')).toBeVisible();
  // whoever has copied theirs goes on
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog');
  await expect.element(dialog.getByText('Your own files that won’t be there')).toBeVisible();
  await dialog.getByRole('button', { name: 'Install and restart' }).click();
  await expect.poll(starts).toEqual([['start', start()]]);
});

test('a reload with the packages here shows the files again: what was unticked isn’t brought back unseen', async () => {
  router.files = ownFiles();
  const screen = await open(here(['htop']));
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await screen.getByRole('checkbox', { name: /backup\.sh/ }).click();
  await button(screen, 'Continue').click();
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.poll(starts).toEqual([['start', start({ packages: true, names: ['htop'] })]]);
});

test('a file that changes while the packages are here goes back to the list from the last step', async () => {
  router.files = ownFiles({ room: room(10_000_000) });
  const screen = await open(here(['htop']));
  await button(screen, 'Continue').click();
  router.files = ownFiles({ files: [own('/bin/other.sh')], room: room(10_000_000) });
  await button(screen, 'Install…').click();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.element(screen.getByText('/bin/backup.sh', { exact: true })).toBeVisible();
  expect(screen.getByRole('dialog').query()).toBeNull();
  await button(screen, 'Continue').click();
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog').getByText('/bin/other.sh')).toBeVisible();
});

test('after a reload with every download failed, going on without them shows the files first', async () => {
  router.files = ownFiles();
  const screen = await open(ready({ transfer: transfer({ htop: 'failed' }) }));
  await button(screen, 'Install without packages…').click();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  expect(screen.getByRole('dialog').query()).toBeNull();
  expect(starts()).toEqual([]);
});

test('nothing starts under a backup that’s still coming; one that failed can be tried again', async () => {
  let end: (answer: Response) => void = () => undefined;
  const download = vi.spyOn(globalThis, 'fetch').mockImplementation(
    () =>
      new Promise((resolve) => {
        end = resolve;
      }),
  );
  try {
    const screen = await open(bare());
    await button(screen, 'Install…').click();
    const dialog = screen.getByRole('dialog');
    const install = dialog.getByRole('button', { name: 'Install and restart' });
    const save = dialog.getByRole('button', { name: /backup/ });
    await expect.element(install).toBeEnabled();
    await save.click();
    await expect.element(install).toBeDisabled();
    end(new Response('no', { status: 500 }));
    await expect.element(install).toBeEnabled();
    await expect.element(dialog.getByText(/500/)).toBeVisible();
    await expect.element(save).toBeEnabled();
    expect(starts()).toEqual([]);
  } finally {
    download.mockRestore();
  }
});

test('an answer that takes too long isn’t a no: the router says how it went', async () => {
  router.files = ownFiles();
  router.on.start = () => {
    now(bare({ stage: 'starting' }));
    throw new UbusError('milkflint.upgrade', 'start', UbusStatus.timeout);
  };
  const screen = await open(bare());
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.poll(() => starts().length).toBe(1);
  // it's still at it: nothing to press twice
  expect(button(screen, 'Install…').query()).toBeNull();
  now(bare({ problem: { code: 'changed', detail: '/bin/backup.sh' } }));
  await expect.element(screen.getByText('Something has changed since you looked')).toBeVisible();
  expect(screen.getByText(/never got the request/).query()).toBeNull();
  expect(starts()).toHaveLength(1);
});

test('an upgrade that stopped with its files still on the list says so, and doesn’t say that nothing changed', async () => {
  router.on.start = () => {
    now(bare({ problem: { code: 'unrestored', detail: '/etc/sysupgrade.conf: No space left on device' } }));
    return { started: true, error: null };
  };
  const screen = await open(bare());
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(screen.getByText('The upgrade stopped, and your files are still on the list')).toBeVisible();
  expect(screen.getByText(/nothing was changed/i).query()).toBeNull();
  await expect.element(button(screen, 'Install…')).toBeEnabled();
});

test('stopping a download goes back to the report', async () => {
  router.on.cancel = () => {
    now(ready());
  };
  const screen = await open(downloading({ htop: 'loading' }));
  await button(screen, 'Stop').click();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.poll(asked).toEqual(['cancel']);
  // what was chosen, on this page or before a reload, stays chosen
  await expect.element(screen.getByRole('checkbox', { name: /htop/ })).toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /mosquitto/ })).not.toBeChecked();
});

test('erasing is always asked for twice, says so in red, and takes no packages', async () => {
  const screen = await open(here(['htop']));
  await button(screen, 'Back to review').click();
  await screen.getByRole('switch', { name: 'Keep settings' }).click();
  await expect.element(screen.getByText('Installing this erases every setting')).toBeVisible();
  await expect.element(screen.getByText('5 packages you added will be gone')).toBeVisible();
  expect(screen.getByRole('checkbox').query()).toBeNull();
  await button(screen, 'Install…').click();
  const dialog = screen.getByRole('dialog', { name: 'Install and erase every setting?' });
  await expect.element(dialog.getByText('All settings are erased')).toBeVisible();
  await expect.element(dialog.getByRole('button', { name: 'Download a backup first' })).toBeVisible();
  expect(dialog.getByRole('button', { name: 'Install and restart' }).query()).toBeNull();
  await dialog.getByRole('button', { name: 'Cancel' }).click();
  expect(asked()).toEqual([]);
  await button(screen, 'Install…').click();
  await expect.element(dialog.getByRole('button', { name: 'Erase and install' })).toHaveClass('bg-destructive');
  await dialog.getByRole('button', { name: 'Erase and install' }).click();
  await expect.poll(() => router.asked).toEqual([['start', start({ keep: false })]]);
});

test('the choice to erase isn’t remembered over a reload or for another image', async () => {
  const first = await open(ready());
  await first.getByRole('switch', { name: 'Keep settings' }).click();
  await expect.element(first.getByRole('switch', { name: 'Keep settings' })).not.toBeChecked();
  now(ready({ image: image({ sha256: 'cd'.repeat(32) }) }));
  await first.client.invalidateQueries();
  await expect.element(first.getByRole('switch', { name: 'Keep settings' })).toBeChecked();
  // nor for the same file, chosen again
  await first.getByRole('switch', { name: 'Keep settings' }).click();
  const same = router.status;
  router.on.discard = () => {
    now(status());
  };
  await button(first, 'Choose another image').click();
  await expect.element(title(first, 'Choose the firmware')).toBeVisible();
  now(same);
  await first.client.invalidateQueries();
  await expect.element(first.getByRole('switch', { name: 'Keep settings' })).toBeChecked();
  await first.unmount();
  const second = await open(ready());
  await expect.element(second.getByRole('switch', { name: 'Keep settings' })).toBeChecked();
});

test('a stock OpenWrt image starts with erased settings, and never takes packages', async () => {
  const stock = image({
    name: 'openwrt-25.12.6-mediatek-filogic-glinet_gl-mt6000-squashfs-sysupgrade.bin',
    firmware: { distribution: 'OpenWrt', version: '25.12.6', revision: 'r33600', kernel: '6.12.121' },
    direction: 'unknown',
    carries: false,
  });
  const screen = await open(ready({ image: stock }));
  const keep = screen.getByRole('switch', { name: 'Keep settings' });
  await expect.element(keep).not.toBeChecked();
  await expect.element(screen.getByText('OpenWrt 25.12.6')).toBeVisible();
  await keep.click();
  await expect.element(screen.getByText(/can’t take packages along/)).toBeVisible();
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.poll(() => router.asked).toEqual([['start', start()]]);
});

test('going back to an older version says so, in the report and in the last question', async () => {
  const screen = await open(ready({ image: image({ direction: 'older' }), plan: plan({ packages: [], files: [] }) }));
  await expect.element(screen.getByText('Older', { exact: true })).toBeVisible();
  await expect.element(screen.getByText('This goes back to an older version')).toBeVisible();
  await expect.element(screen.getByText(/haven’t added any packages/)).toBeVisible();
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog').getByText('It’s an older version')).toBeVisible();
});

test('an image that fails its checks isn’t installed unless that’s asked for', async () => {
  const wrong = image({
    valid: false,
    failed: ['fwtool_device_match'],
    output: 'Device not supported',
    firmware: null,
    carries: false,
  });
  const screen = await open(ready({ image: wrong, plan: plan({ packages: [], files: [] }) }));
  await expect.element(screen.getByText('Failed checks: fwtool_device_match.')).toBeVisible();
  await expect.element(button(screen, 'Install…')).toBeDisabled();
  await screen.getByRole('switch', { name: 'Install anyway' }).click();
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog').getByText('It failed the router’s checks')).toBeVisible();
  await button(screen, 'Install and restart').click();
  await expect.poll(() => router.asked).toEqual([['start', start({ force: true })]]);
});

test('one that can’t be forced has no such switch', async () => {
  const screen = await open(ready({ image: image({ valid: false, forceable: false }) }));
  await expect.element(button(screen, 'Install…')).toBeDisabled();
  expect(screen.getByRole('switch', { name: 'Install anyway' }).query()).toBeNull();
});

test('more than fits can’t be downloaded, and says by how much', async () => {
  const screen = await open(ready({ plan: plan({ room: { memory: 400_000, storage: 50_000_000 } }) }));
  // the first picks fit: htop and mosquitto
  await expect.element(screen.getByText(/isn’t room for all of them/)).toBeVisible();
  await expect.element(button(screen, 'Download 2 packages')).toBeEnabled();
  await screen.getByRole('checkbox', { name: /rsync/ }).click();
  await expect.element(screen.getByText('634.8 KB of 390.6 KB memory')).toBeVisible();
  await expect.element(button(screen, 'Download 3 packages')).toBeDisabled();
});

test('sources that can’t be read: who it’s about, another look, and no push to install without', async () => {
  const unknown = plan({ files: [], packages: [pkg('htop', { state: 'unknown', reason: 'feed', next: null })] });
  const screen = await open(ready({ plan: unknown, problem: { code: 'feed', detail: null } }));
  await expect.element(screen.getByText('Couldn’t read the package lists')).toBeVisible();
  await expect.element(button(screen, 'Install without packages…')).toBeVisible();
  router.on.check = () => {
    now(ready());
  };
  await button(screen, 'Check again').click();
  await expect.element(screen.getByRole('checkbox', { name: /htop/ })).toBeChecked();
  await expect.poll(() => router.asked).toEqual([['check', {}]]);
});

test('an upgrade the router refuses, or that stops before it began, comes back with the reason', async () => {
  router.on.start = () => ({ started: false, error: 'packages' });
  const screen = await open(here(['htop']));
  const install = async () => {
    await button(screen, 'Install…').click();
    await button(screen, 'Install and restart').click();
  };
  await install();
  await expect.element(screen.getByText(/downloaded package is missing or changed/)).toBeVisible();
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  expect(sessionStorage.getItem(STARTED)).toBeNull();

  router.on.start = () => {
    now({ ...here(['htop']), stage: 'starting' });
  };
  await install();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.poll(() => asked().length).toBe(2);
  now({ ...here(['htop']), problem: { code: 'flash', detail: 'no space left' } });
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await expect.element(screen.getByText('The upgrade stopped before it began')).toBeVisible();
  await expect.element(button(screen, 'Install…')).toBeEnabled();
  expect(restart.waits.every((w) => w.signal.aborted)).toBe(true);
  await vi.waitFor(() => {
    expect(sessionStorage.getItem(STARTED)).toBeNull();
  });
});

test('a connection lost as the upgrade starts counts as started', async () => {
  const screen = await open(here(['htop']));
  await button(screen, 'Install…').click();
  router.away = true;
  await button(screen, 'Install and restart').click();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.poll(() => router.lost).toContain('start');
  expect(sessionStorage.getItem(STARTED)).not.toBeNull();
  // it never got the request after all
  router.away = false;
  await screen.client.invalidateQueries();
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  await expect
    .element(screen.getByRole('alert'))
    .toHaveTextContent('The router never got the request, so nothing was started. Try again.');
  await expect.element(button(screen, 'Install…')).toBeEnabled();
  expect(sessionStorage.getItem(STARTED)).toBeNull();
});

test('a file from this device: sent with its name, stopped, refused, or dropped anywhere', async () => {
  const screen = await open();
  const file = (name: string, size = 4) => new File([new Uint8Array(size)], name);
  const input = screen.getByLabelText(/Choose a firmware file/);
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  const drag = (type: string, dropped: File) => {
    const data = new DataTransfer();
    data.items.add(dropped);
    document.body.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true }));
  };
  drag('drop', file('huge.bin', 129 * 1024 * 1024));
  await expect.element(screen.getByText(/huge.bin is 129 MB, too big/)).toBeVisible();
  expect(uploads.names).toEqual([]);

  uploads.next = () => new Promise(() => undefined);
  await userEvent.upload(input, file('milkflint-a-sysupgrade.bin'));
  await expect.element(title(screen, 'Sending the file to the router')).toBeVisible();
  await expect.element(screen.getByText('42%')).toBeVisible();
  await expect.element(screen.getByText(/Keep this page open/)).toBeVisible();
  await button(screen, 'Stop').click();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  expect(screen.getByRole('alert').query()).toBeNull();
  expect(asked()).toEqual([]);

  uploads.next = () => Promise.reject(new Error('The upload failed (413). Try again.'));
  await userEvent.upload(input, file('milkflint-b-sysupgrade.bin'));
  await expect.element(screen.getByText('The upload failed (413). Try again.')).toBeVisible();

  uploads.next = () => Promise.resolve();
  router.on.check = () => {
    now(ready());
  };
  drag('dragenter', file('milkflint-c-sysupgrade.bin'));
  await expect.element(screen.getByText('Drop it to upload')).toBeVisible();
  drag('drop', file('milkflint-c-sysupgrade.bin'));
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.poll(() => router.asked).toEqual([['check', { name: 'milkflint-c-sysupgrade.bin' }]]);
  // with an image there, a second one dropped does nothing
  drag('drop', file('milkflint-c-sysupgrade.bin'));
  expect(uploads.names).toHaveLength(3);
});

test('GitHub out of reach, and a router that already runs the newest', async () => {
  router.releases = { newest: null, problem: { code: 'offline', detail: null } };
  const screen = await open();
  await button(screen, 'Check for a new release').click();
  await expect.element(screen.getByText('Couldn’t reach GitHub')).toBeVisible();
  router.releases = {
    problem: null,
    newest: {
      version: '1.0.0b9',
      published: 'nonsense',
      prerelease: false,
      size: 1024,
      notes: 'https://github.com/x',
      direction: 'same',
    },
  };
  await button(screen, 'Try again').click();
  await expect.element(screen.getByText(/already runs it/)).toBeVisible();
  await expect.element(screen.getByText('Release · 1 KB')).toBeVisible();
  await expect.element(button(screen, 'Download it again')).toBeVisible();
});

test('a release MilkFlint didn’t sign is refused, and says so', async () => {
  const screen = await open(status({ problem: { code: 'signature', detail: null } }));
  await expect.element(screen.getByRole('alert').getByText('This release isn’t signed by MilkFlint')).toBeVisible();
});

test('a release that isn’t the published file is thrown away, and says so', async () => {
  const screen = await open(status({ problem: { code: 'checksum', detail: null } }));
  await expect.element(screen.getByRole('alert').getByText('The file isn’t the one that was published')).toBeVisible();
  await expect.element(button(screen, 'Check for a new release')).toBeEnabled();
});

test('by keyboard alone: pick, download, and the last question, with the focus never lost', async () => {
  router.on.download = () => {
    now(downloading({ mosquitto: 'loading', rsync: 'waiting' }));
  };
  const screen = await open(ready());
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  const box = screen.getByRole('checkbox', { name: /htop/ });
  for (let i = 0; i < 30 && document.activeElement !== box.element(); i++) await userEvent.keyboard('{Tab}');
  expect(document.activeElement).toBe(box.element());
  await userEvent.keyboard(' ');
  await expect.element(box).not.toBeChecked();
  const download = button(screen, 'Download 2 packages');
  for (let i = 0; i < 30 && document.activeElement !== download.element(); i++) await userEvent.keyboard('{Tab}');
  await userEvent.keyboard('{Enter}');
  // the button is gone: the next step's title has the focus, and is read out
  await expect.element(title(screen, 'Downloading your packages')).toHaveFocus();
  now(here(['mosquitto', 'rsync']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  const install = button(screen, 'Install…');
  for (let i = 0; i < 10 && document.activeElement !== install.element(); i++) await userEvent.keyboard('{Tab}');
  await userEvent.keyboard('{Enter}');
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  await userEvent.keyboard('{Escape}');
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
  await expect.element(install).toHaveFocus();
  await expect.poll(asked).toEqual(['download']);
});

test('opening the page doesn’t move the focus, and the current step is marked', async () => {
  const screen = await open(ready());
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  expect(document.activeElement).toBe(document.body);
  const current = screen.getByRole('list', { name: 'Upgrade steps' }).element().querySelectorAll('[aria-current="step"]');
  expect([...current].map((el) => el.textContent)).toEqual(['Review']);
});

test('the packages brought along: installing, then what didn’t work, again from the internet, then done', async () => {
  const going = last({ htop: 'installed', rsync: 'installing', mosquitto: 'waiting' }, { finished: false });
  const screen = await open(status({ last: going, installing: true }));
  await expect.element(screen.getByText('Upgrade finished')).toBeVisible();
  await expect.element(screen.getByText('Installing your packages: 1 of 3 done')).toBeVisible();
  expect(button(screen, 'Done').query()).toBeNull();

  now(
    status({
      last: last(
        { htop: 'installed', rsync: 'failed', mosquitto: 'installed' },
        { later: [{ name: 'kmod-old', reason: 'kernel' }] },
      ),
    }),
  );
  await expect.element(screen.getByText('2 of 4 packages are back')).toBeVisible();
  await expect.element(screen.getByText('The router ran out of room.')).toBeVisible();
  router.on.restore_packages = () => {
    now({ ...router.status, retry: { busy: true, current: 'rsync', error: null, failed: [] } });
  };
  await button(screen, 'Try them again').click();
  await expect.poll(() => router.asked).toEqual([['restore_packages', { names: ['rsync', 'kmod-old'] }]]);
  await expect.element(button(screen, 'Installing…')).toBeDisabled();

  now(status({ last: last({ htop: 'installed', rsync: 'installed', mosquitto: 'installed' }) }));
  await expect.element(screen.getByText('3 packages are back')).toBeVisible();
  router.on.dismiss = () => {
    now(status({ last: { ...last({ htop: 'installed' }), seen: true } }));
  };
  await button(screen, 'Done').click();
  await expect.element(screen.getByText('Upgrade finished')).not.toBeInTheDocument();
});

test('after the reload: did it restart?', async () => {
  // up for a minute (upgrade-router.ts), Install pressed five minutes ago: it did
  sessionStorage.setItem(STARTED, String(Date.now() - 300_000));
  const first = await open();
  await expect.element(first.getByText(/The router restarted 1m ago and runs MilkFlint 1.0.0b9/)).toBeVisible();
  expect(sessionStorage.getItem(STARTED)).toBeNull();
  await first.unmount();
  sessionStorage.setItem(STARTED, String(Date.now() - 20_000));
  const second = await open();
  await expect.element(second.getByText('The router didn’t restart')).toBeVisible();
});

test('on a phone no step scrolls sideways, and the buttons fill the card', async () => {
  await page.viewport(360, 800);
  router.files = ownFiles({
    files: [...ownFiles().files, own('/usr/local/bin/a-script-with-a-very-long-name-that-never-ends-at-all.sh')],
    room: room(10_000_000),
  });
  const long = plan();
  long.packages = [
    ...long.packages,
    pkg('luci-app-with-a-very-long-package-name-that-never-ends', { needs: [0], now: '1.0.20261219.abcdef-r1' }),
  ];
  const states: Status[] = [
    status(),
    status({ stage: 'checking', image: image() }),
    ready({ plan: long }),
    ready({ transfer: transfer({ htop: 'failed', rsync: 'done' }) }),
    here(['htop']),
    status({ last: last({ htop: 'failed' }) }),
  ];
  for (const state of states) {
    const screen = await open(state);
    await expect.element(screen.getByRole('list', { name: 'Upgrade steps' })).toBeVisible();
    expect(document.documentElement.scrollWidth, state.stage).toBeLessThanOrEqual(360);
    await screen.unmount();
  }
  const screen = await open(here(['htop']));
  await button(screen, 'Continue').click();
  const install = button(screen, 'Install…');
  await expect.element(install).toBeVisible();
  expect(install.element().getBoundingClientRect().width).toBeGreaterThan(260);
  await install.click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  const dialog = screen.getByRole('dialog').element().getBoundingClientRect();
  expect(dialog.left).toBeGreaterThanOrEqual(0);
  expect(dialog.right).toBeLessThanOrEqual(360);
  expect(dialog.height).toBeLessThanOrEqual(800);
});

test('an upgrade that stopped, then another step: it isn’t blamed on a lost request', async () => {
  router.on.start = () => {
    now({ ...here(['htop']), stage: 'starting' });
  };
  const screen = await open(here(['htop']));
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.poll(asked).toEqual(['start']);
  now({ ...here(['htop']), problem: { code: 'flash', detail: 'no space left' } });
  await expect.element(screen.getByText('The upgrade stopped before it began')).toBeVisible();
  // another browser went on with the image, and is back at this step
  now(here(['htop']));
  await screen.client.invalidateQueries();
  await expect.element(screen.getByText('The upgrade stopped before it began')).not.toBeInTheDocument();
  expect(screen.getByText(/never got the request/).query()).toBeNull();
  // the packages again: what stopped it is over
  now(downloading({ htop: 'loading' }));
  await screen.client.invalidateQueries();
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  now(here(['htop']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  expect(screen.getByText(/never got the request/).query()).toBeNull();
});

test('why the router refused to start isn’t said again after another step', async () => {
  router.on.start = () => ({ started: false, error: 'busy' });
  const screen = await open(here(['htop']));
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(screen.getByRole('alert')).toBeVisible();
  now(downloading({ htop: 'loading' }));
  await screen.client.invalidateQueries();
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  now(here(['htop']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  expect(screen.getByRole('alert').query()).toBeNull();
});

test('an upload that arrived but can’t be checked isn’t called lost', async () => {
  router.on.check = () => ({ started: false, error: 'busy' });
  const screen = await open();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  await userEvent.upload(screen.getByLabelText(/Choose a firmware file/), new File(['x'], 'milkflint-sysupgrade.bin'));
  await expect.element(screen.getByText(/The router is busy/)).toBeVisible();
  expect(screen.getByText('The file didn’t get to the router').query()).toBeNull();
});

test('packages nobody could look up stay listed after an upgrade that stopped', async () => {
  const unknown = plan({ files: [], packages: [pkg('htop', { state: 'unknown', reason: 'feed', next: null })] });
  const screen = await open(ready({ plan: unknown, problem: { code: 'flash', detail: null } }));
  await expect.element(screen.getByText('The upgrade stopped before it began')).toBeVisible();
  await expect.element(screen.getByText('htop', { exact: true })).toBeVisible();
  await expect.element(button(screen, 'Check again')).toBeVisible();
});

test('trying again that didn’t work says so', async () => {
  const left = last({ htop: 'installed', rsync: 'failed' });
  const screen = await open(status({ last: left }));
  router.on.restore_packages = () => {
    now(status({ last: left, retry: { busy: true, current: 'rsync', error: null, failed: [] } }));
  };
  await button(screen, 'Try it again').click();
  await expect.element(button(screen, 'Installing…')).toBeDisabled();
  now(status({ last: left, retry: { busy: false, current: null, error: null, failed: ['rsync'] } }));
  await expect.element(button(screen, 'Try it again')).toBeEnabled();
  await expect.element(screen.getByRole('alert')).toBeVisible();
});

test('a button pressed twice never presses the next step’s', async () => {
  const screen = await open(here(['htop']));
  const back = button(screen, 'Back to review');
  await expect.element(back).toBeVisible();
  (back.element() as HTMLElement).focus();
  await userEvent.keyboard('{Enter}');
  await userEvent.keyboard('{Enter}');
  await expect.element(title(screen, 'Review the upgrade')).toHaveFocus();
  expect(asked()).toEqual([]);
  await button(screen, 'Choose another image').click();
  await expect.poll(asked).toEqual(['discard']);
});

test('the wait for the restart outlives the page, and the router isn’t asked while it’s gone', async () => {
  const screen = await open(here(['htop']));
  router.on.start = () => {
    now({ ...here(['htop']), stage: 'starting' });
  };
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(title(screen, /don’t unplug the router/)).toBeVisible();
  await expect.element(screen.getByText('Starting the upgrade…')).toBeVisible();
  await expect.poll(asked).toEqual(['start']);
  await expect.poll(() => restart.waits.length).toBe(1);
  const [wait] = restart.waits;
  wait?.onPhase('offline');
  await expect.element(screen.getByText(/the router is offline/)).toBeVisible();
  const looks = router.looks;
  await new Promise((r) => setTimeout(r, 1500));
  expect(router.looks).toBe(looks);
  // it only missed a beat
  wait?.onPhase('starting');
  await expect.poll(() => router.looks).toBeGreaterThan(looks);
  expect(wait?.here()).toBe(true);
  // the router is back and wants a new sign-in: that takes the page's place
  await screen.unmount();
  expect(wait?.signal.aborted).toBe(false);
  expect(wait?.here()).toBe(false);
  // opened again meanwhile, there's still one wait
  const again = await open();
  await expect.element(title(again, /don’t unplug the router/)).toBeVisible();
  await expect.poll(() => restart.waits.map((w) => w.signal.aborted)).toEqual([true, false]);
});

test('the last question closes when the image it’s about is replaced, and stays closed', async () => {
  const screen = await open(here(['htop']));
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  now(status({ stage: 'checking' }));
  await screen.client.invalidateQueries();
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
  const other = image({ sha256: 'cd'.repeat(32) });
  now({ ...here(['htop']), image: other });
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
  expect(screen.getByRole('dialog').query()).toBeNull();
  // nor does the same image, with something else to say about its packages
  await button(screen, 'Install…').click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  now(ready({ image: other }));
  await screen.client.invalidateQueries();
  await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
});

test('packages the router can’t read are said to be lost, before the last button', async () => {
  const screen = await open(ready({ plan: null, problem: { code: 'database', detail: null } }));
  await expect.element(screen.getByText('Couldn’t read your packages')).toBeVisible();
  await button(screen, 'Install without packages…').click();
  await expect.element(screen.getByRole('dialog').getByText('Packages you added won’t be there')).toBeVisible();
});

test('what the router refuses is said once, and not about the next image', async () => {
  router.on.start = () => {
    now({ ...here(['htop']), problem: { code: 'packages', detail: null } });
    return { started: false, error: 'packages' };
  };
  const screen = await open(here(['htop']));
  await button(screen, 'Install…').click();
  await button(screen, 'Install and restart').click();
  await expect.element(screen.getByText(/downloaded package is missing or changed/)).toBeVisible();
  expect(screen.getByRole('alert').elements()).toHaveLength(1);
  // the way on is the one it names, and nothing says that they're ready
  await expect.element(title(screen, 'Your packages need downloading again')).toHaveFocus();
  expect(button(screen, 'Install…').query()).toBeNull();
  expect(screen.getByText(/checked and waiting/).query()).toBeNull();
  router.on.download = () => ({ started: false, error: 'memory' });
  await button(screen, 'Download again').click();
  await expect.poll(() => router.asked.at(-1)).toEqual(['download', { names: ['htop'] }]);
  await expect.element(screen.getByText(/Not enough free memory/)).toBeVisible();
  now(ready({ image: image({ sha256: 'cd'.repeat(32) }) }));
  await screen.client.invalidateQueries();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  await expect.element(screen.getByText(/Not enough free memory/)).not.toBeInTheDocument();
});

const newest = (): typeof router.releases => ({
  problem: null,
  newest: {
    version: '1.0.0b10',
    published: '2026-12-20T10:00:00Z',
    prerelease: true,
    size: 39_000_000,
    notes: 'https://github.com/OddBlueDog/openwrt/releases/tag/milkflint-1.0.0b10',
    direction: 'newer',
  },
});

test('a release: the keyboard goes on to it, a stopped download finds it again, a forgotten one is asked for', async () => {
  router.releases = newest();
  router.on.fetch = () => {
    now(status({ stage: 'fetching', transfer: { version: '1.0.0b10', received: 0, total: 39_000_000, packages: [] } }));
  };
  router.on.cancel = () => {
    now(status());
  };
  const screen = await open();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  await expect.element(screen.getByText('Not chosen yet')).toBeVisible();
  (button(screen, 'Check for a new release').element() as HTMLElement).focus();
  // long enough for the browser to take the focus off a button that's turned off
  router.takes = 300;
  await userEvent.keyboard('{Enter}');
  await expect.poll(() => document.activeElement).toBe(document.body);
  await expect.element(button(screen, 'Download to the router')).toHaveFocus();
  router.takes = 0;
  await userEvent.keyboard('{Enter}');
  await expect.element(title(screen, 'Downloading the release')).toHaveFocus();
  await expect.element(screen.getByText('On its way')).toBeVisible();
  await button(screen, 'Stop').click();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  expect(asked()).toEqual(['releases', 'fetch', 'cancel']);
  // the router was asked again since: it knows no release any more
  router.on.fetch = () => ({ started: false, error: 'no_release' });
  await button(screen, 'Download to the router').click();
  await expect.element(button(screen, 'Check again')).toBeVisible();
  router.on.fetch = () => undefined;
  await button(screen, 'Check again').click();
  await expect.element(button(screen, 'Download to the router')).toBeVisible();
  expect(screen.getByRole('alert').query()).toBeNull();
});

test('an image being looked at can be stopped, and is said to be here', async () => {
  const screen = await open(status({ stage: 'checking' }));
  await expect.element(title(screen, 'Checking the image')).toBeVisible();
  await expect.element(screen.getByText('Being checked')).toBeVisible();
  await button(screen, 'Stop').click();
  await expect.poll(asked).toEqual(['cancel']);
});

test('downloading again never says that it failed before it has begun', async () => {
  const screen = await open(ready({ transfer: transfer({ htop: 'done', rsync: 'failed' }) }));
  await button(screen, 'Change packages').click();
  await expect.element(title(screen, 'Review the upgrade')).toBeVisible();
  const seen: (string | null)[] = [];
  const watch = new MutationObserver(() => seen.push(document.querySelector('h2')?.textContent ?? null));
  watch.observe(document.body, { subtree: true, childList: true, characterData: true });
  router.on.download = () => {
    now(downloading({ htop: 'loading', rsync: 'waiting' }));
  };
  await button(screen, 'Download 2 packages').click();
  await expect.element(title(screen, 'Downloading your packages')).toBeVisible();
  watch.disconnect();
  expect(seen).not.toContain('1 package couldn’t be downloaded');
  // the next time, too, it goes on by itself
  now(here(['htop', 'rsync']));
  await expect.element(title(screen, 'Ready to install')).toBeVisible();
});

test('Done puts the last upgrade away and goes on from the step, or says that it couldn’t', async () => {
  router.on.dismiss = () => ({ done: false });
  const screen = await open(status({ last: last({ htop: 'installed' }) }));
  await button(screen, 'Done').click();
  await expect.element(screen.getByRole('alert')).toBeVisible();
  router.on.dismiss = () => {
    now(status({ last: last({ htop: 'installed' }, { seen: true }) }));
  };
  (button(screen, 'Done').element() as HTMLElement).focus();
  await userEvent.keyboard('{Enter}');
  await expect.element(title(screen, 'Choose the firmware')).toHaveFocus();
});

test('erasing to GL.iNet’s firmware promises no address of ours', async () => {
  const theirs = image({
    name: 'openwrt-mt6000-4.7.4-0925-1758792105.bin',
    firmware: { distribution: 'OpenWrt', version: '21.02', revision: null, kernel: '5.4.211' },
    carries: false,
  });
  router.on.start = () => {
    now({ ...router.status, stage: 'starting' });
  };
  const screen = await open(ready({ image: theirs }));
  await button(screen, 'Install…').click();
  await button(screen, 'Erase and install').click();
  await expect.element(screen.getByText(/GL.iNet’s own factory settings/)).toBeVisible();
  expect(screen.getByText(/192\.168\.1\.1/).query()).toBeNull();
});

test('while packages are being installed no image is taken, by hand or dropped', async () => {
  const screen = await open(status({ last: last({ htop: 'installing' }, { finished: false }), installing: true }));
  await expect.element(screen.getByText('Packages are being installed')).toBeVisible();
  await expect.element(screen.getByLabelText(/Choose a firmware file/)).toBeDisabled();
  await expect.element(button(screen, 'Check for a new release')).toBeDisabled();
  const data = new DataTransfer();
  data.items.add(new File(['x'], 'milkflint-sysupgrade.bin'));
  document.body.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  expect(uploads.names).toEqual([]);
});

test('two drops before the page redraws cannot send two files to the same firmware path', async () => {
  uploads.next = () => new Promise(() => undefined);
  const screen = await open();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  for (const name of ['first.bin', 'second.bin']) {
    const data = new DataTransfer();
    data.items.add(new File(['x'], name));
    document.body.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  }
  await expect.element(screen.getByText('42%')).toBeVisible();
  await button(screen, 'Stop').click();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  expect(uploads.names).toEqual(['first.bin']);
  expect(screen.client.isMutating()).toBe(0);
});

test('leaving the page stops an upload', async () => {
  const sent = Promise.withResolvers<undefined>();
  let upload: AbortSignal | undefined;
  uploads.uploadImage.mockImplementationOnce((_file, _onProgress, signal) => {
    upload = signal;
    return sent.promise;
  });
  const screen = await open();
  await expect.element(title(screen, 'Choose the firmware')).toBeVisible();
  await userEvent.upload(screen.getByLabelText(/Choose a firmware file/), new File(['x'], 'milkflint-sysupgrade.bin'));
  await expect.element(title(screen, 'Sending the file to the router')).toBeVisible();
  // The heading can appear before the mutation starts the request.
  await expect.poll(() => upload?.aborted).toBe(false);
  await screen.unmount();
  expect(upload?.aborted).toBe(true);
  // Even if the last bytes got through as we left, don't start the check.
  sent.resolve(undefined);
  await expect.poll(() => screen.client.isMutating()).toBe(0);
  expect(asked()).not.toContain('check');
});

test('all or none of the packages, and what the firmware’s own change', async () => {
  const screen = await open(ready());
  await button(screen, 'Pick none').click();
  await expect.element(screen.getByRole('checkbox', { name: /htop/ })).not.toBeChecked();
  await expect.element(button(screen, 'Install without packages…')).toBeVisible();
  await button(screen, 'Pick all').click();
  await expect.element(button(screen, 'Download 3 packages')).toBeEnabled();
  await expect.element(screen.getByRole('checkbox', { name: /tagged/ })).not.toBeChecked();
  await screen.getByText('Changes in its own packages').click();
  await expect.element(screen.getByText('dnsmasq')).toBeVisible();
  await expect.element(screen.getByText('2.91 → 2.92')).toBeVisible();
});

test('one an earlier upgrade couldn’t bring comes along now; one that stopped the router is asked about', async () => {
  const missed = plan({
    packages: [
      pkg('arp-scan', { now: null, needs: [0] }),
      pkg('kmod-old', { now: null, state: 'unavailable', reason: 'kernel', next: null }),
      pkg('rsync', { now: null, ask: 'interrupted', needs: [3] }),
    ],
  });
  const screen = await open(ready({ plan: missed }));
  await expect.element(screen.getByRole('checkbox', { name: /arp-scan/ })).toBeChecked();
  await expect.element(screen.getByRole('checkbox', { name: /rsync.*restarted twice/ })).not.toBeChecked();
  expect(screen.getByText(/Not installed now/).elements()).toHaveLength(3);
  // none of them is here to be lost
  await screen.getByRole('checkbox', { name: /arp-scan/ }).click();
  await button(screen, 'Install without packages…').click();
  await expect.element(screen.getByRole('dialog')).toBeVisible();
  expect(screen.getByText(/won’t be there/).query()).toBeNull();
});

test('many packages scroll in a box of their own', async () => {
  const many = Array.from({ length: 60 }, (_, i) => pkg(`package-${String(i)}`, { needs: [0] }));
  const screen = await open(ready({ plan: plan({ packages: many }) }));
  await expect.element(button(screen, 'Download 60 packages')).toBeVisible();
  const first = screen
    .getByRole('checkbox', { name: /package-0/ })
    .element()
    .getBoundingClientRect();
  const next = button(screen, 'Download 60 packages').element().getBoundingClientRect();
  expect(next.top - first.top).toBeLessThan(700);
});

/** The review with two that can't come along: one installed now, one an earlier upgrade couldn't bring. */
const twoOut = (change: { dropped?: boolean; gone?: boolean } = {}): Status =>
  ready({
    plan: plan({
      packages: [
        pkg('htop', { needs: [0] }),
        pkg('kmod-old', { state: 'unavailable', reason: 'kernel', next: null, dropped: change.dropped === true }),
        ...(change.gone === true
          ? []
          : [pkg('left-before', { state: 'unavailable', reason: 'not_in_feeds', now: null, next: null })]),
      ],
    }),
  });

test('a package that can’t come along can be forgotten, or not tried again after this upgrade', async () => {
  const screen = await open(twoOut());
  await expect
    .element(screen.getByRole('link', { name: 'System → Packages' }))
    .toHaveAttribute('href', expect.stringMatching(/#\/packages$/));

  // one that isn't here now goes from the list at once, and the keyboard goes on from the group
  router.on.forget = () => {
    now(twoOut({ gone: true }));
  };
  await userEvent.click(button(screen, 'Forget: left-before'));
  await expect.element(screen.getByText('left-before')).not.toBeInTheDocument();
  expect(router.asked).toEqual([['forget', { names: ['left-before'] }]]);
  await expect.element(screen.getByRole('heading', { name: 'Can’t come along' })).toHaveFocus();

  // one that's installed stays until the upgrade, and can be taken back
  router.on.forget = () => {
    now(twoOut({ gone: true, dropped: true }));
  };
  router.on.remember = () => {
    now(twoOut({ gone: true }));
  };
  await userEvent.click(button(screen, 'Don’t try again: kmod-old'));
  await expect.element(screen.getByText('This upgrade removes it, and later ones won’t look for it.')).toBeVisible();
  const back = button(screen, 'Try again after all: kmod-old');
  await expect.element(back).toHaveFocus();
  await userEvent.click(back);
  await expect.element(button(screen, 'Don’t try again: kmod-old')).toHaveFocus();
  await expect.element(screen.getByText(/later ones won’t look for it/)).not.toBeInTheDocument();
  expect(router.asked.slice(1)).toEqual([
    ['forget', { names: ['kmod-old'] }],
    ['remember', { names: ['kmod-old'] }],
  ]);
});

test('a router that can’t change the list says so at the package', async () => {
  const screen = await open(twoOut());
  router.on.forget = () => ({ done: false });
  await button(screen, 'Forget: left-before').click();
  const row = screen.getByRole('listitem').filter({ hasText: 'left-before' });
  await expect.element(row.getByRole('alert').getByText(/couldn’t change the list/)).toBeVisible();
  await expect.element(button(screen, 'Forget: left-before')).toBeVisible();
});

test('on a phone the buttons of what can’t come along stay on the screen', async () => {
  await page.viewport(360, 800);
  const screen = await open(twoOut({ dropped: true }));
  await expect.element(button(screen, 'Try again after all: kmod-old')).toBeVisible();
  expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(360);
});

test('dragging text over the page is left to the browser; a file never opens in its place', async () => {
  await open();
  const text = new DataTransfer();
  text.setData('text/plain', 'htop');
  const file = new DataTransfer();
  file.items.add(new File(['x'], 'photo.jpg'));
  const stopped = (type: string, dataTransfer: DataTransfer): boolean =>
    !document.body.dispatchEvent(new DragEvent(type, { dataTransfer, bubbles: true, cancelable: true }));
  expect(['dragover', 'drop'].map((type) => stopped(type, text))).toEqual([false, false]);
  now(ready());
  await expect.element(page.getByRole('heading', { name: 'Review the upgrade' })).toBeVisible();
  expect(['dragover', 'drop'].map((type) => stopped(type, file))).toEqual([true, true]);
  expect(uploads.names).toEqual([]);
});
