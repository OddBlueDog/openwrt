import { tx } from '@/i18n/core';
// How a package's versions read on the Updates cards, and apk's order of them.
import type { PackageName, UpdateInfo } from '@/lib/api/packages';

/** The package's version as apk gives it, including its build number. */
export function versionLabel(v: string | null | undefined): string {
  return v === null || v === undefined || v === '' ? 'unknown' : v;
}

/** Local revisions start at r1000 and can advance independently of upstream. */
export function packageSource(name: PackageName, version: string): string | undefined {
  if (!/^[0-9][0-9a-z.]*-r[1-9][0-9]{3,}$/.test(version)) return undefined;
  return `https://milkflint-packages.pages.dev/sources/${name}/${version}/SOURCE.txt`;
}

/** apk's order of two versions (0.107.80-r1 after 0.107.79-r3), numbers as numbers. */
export function compareVersions(a: string, b: string): number {
  const pa = a.replace(/-r/, '.').split('.');
  const pb = b.replace(/-r/, '.').split('.');
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = Number(pa[i] ?? 0);
    const y = Number(pb[i] ?? 0);
    if (x !== y) return x < y ? -1 : 1;
  }
  return 0;
}

export interface UpdateChoice {
  installed: string | undefined;
  latest: string | undefined;
  /** The feed has a newer one than the installed one. */
  newer: boolean;
  /** Earlier versions to go back to, newest first. */
  earlier: string[];
  /** Installed as an earlier version on purpose (pinned until the next update). */
  pinned: boolean;
}

export function updateChoice(installed: string | null | undefined, u: UpdateInfo | null | undefined): UpdateChoice {
  const have = installed ?? undefined;
  const versions = [...(u?.versions ?? [])].sort((a, b) => compareVersions(b, a));
  const latest = u?.latest ?? versions[0] ?? undefined;
  return {
    installed: have,
    latest,
    newer: have !== undefined && latest !== undefined && compareVersions(latest, have) > 0,
    earlier: have === undefined ? [] : versions.filter((v) => compareVersions(v, have) < 0),
    pinned: (u?.pinned ?? undefined) !== undefined && u?.pinned === have,
  };
}

/** The Updates card's "Newest tested" row: the version, or why there's none. */
export function newestText(u: UpdateInfo | null | undefined, latest: string | undefined): string {
  if (latest !== undefined) return versionLabel(latest);
  if (u?.error === 'feed') return tx('api', 'packageVersions.couldntReachTheFeed');
  return u?.checked === null || u?.checked === undefined
    ? tx('api', 'packageVersions.notCheckedYet')
    : tx('api', 'packageVersions.noTestedUpdateForThisReleaseYet');
}

export interface RunMessage {
  tone: 'success' | 'error';
  text: string;
}

/** What the Updates card says of the last check or install, once it has finished: undefined for nothing to say. */
export function lastRunMessage(u: UpdateInfo | null | undefined, label: string): RunMessage | undefined {
  if (u === null || u === undefined || u.busy === true || u.ok === null || u.ok === undefined) return undefined;
  const error = (text: string): RunMessage => ({ tone: 'error', text });
  if (u.action === 'check') {
    if (u.ok) return undefined;
    return error(
      u.error === 'feed'
        ? tx('api', 'packageVersions.theRouterCouldntReachMilkFlintsPackageFeed')
        : tx('api', 'packageVersions.theLastCheckDidntWork'),
    );
  }
  if (u.action !== 'install') return undefined;
  const now = versionLabel(u.installed);
  if (u.ok) return { tone: 'success', text: tx('api', 'packageVersions.installed', { now }) };
  const back =
    u.back_on === true
      ? tx('api', 'packageVersions.soIsBackOn', { now })
      : u.back_on === false
        ? tx('api', 'packageVersions.andTheVersionBeforeCouldntGoBack', { now })
        : '.';
  const reasons: Record<string, string> = {
    feed: tx('api', 'packageVersions.theRouterCouldntReachMilkFlintsPackageFeed2'),
    version: tx('api', 'packageVersions.thatVersionIsntOneMilkFlintHasTested'),
    settings: tx('api', 'packageVersions.thatVersionCantReadSSettingsWhich', { label, back }),
    after: tx('api', 'packageVersions.didntWorkWithThatVersion', { label, back }),
    install: tx('api', 'packageVersions.thePackageDidntInstall', { back }),
  };
  return error(reasons[u.error ?? ''] ?? tx('api', 'packageVersions.theLastInstallDidntWork', { back }));
}
