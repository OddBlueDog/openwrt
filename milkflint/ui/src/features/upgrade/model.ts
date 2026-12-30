import { tx } from '@/i18n/core';
// What the Upgrade page makes of the router's answer (milkflint.upgrade
// status): which step it's at, which packages start picked, what they add
// up to, and every reason in words. No React: tests/upgrade-model.test.ts.
import type { MilkflintReply } from '@/lib/ubus-schema.generated';

export type Status = MilkflintReply<'milkflint.upgrade', 'status'>;
export type Image = NonNullable<Status['image']>;
export type Firmware = Status['now'];
export type Plan = NonNullable<Status['plan']>;
export type PlanPackage = Plan['packages'][number];
export type Transfer = NonNullable<Status['transfer']>;
export type Problem = NonNullable<Status['problem']>;
export type LastUpgrade = NonNullable<Status['last']>;
export type Reason = NonNullable<PlanPackage['reason']>;
export type Releases = MilkflintReply<'milkflint.upgrade', 'releases'>;
export type Release = NonNullable<Releases['newest']>;

export const stepNames = () =>
  [
    tx('upgrade', 'model.firmware'),
    tx('upgrade', 'model.review'),
    tx('upgrade', 'imageSteps.download'),
    tx('upgrade', 'model.install'),
  ] as const;
export type Step = 0 | 1 | 2 | 3;

/** "MilkFlint 1.0.0b10"; undefined when it doesn't say. */
export function shortName(firmware: Firmware | null | undefined): string | undefined {
  const parts = [firmware?.distribution, firmware?.version].filter((p) => p !== null && p !== undefined && p !== '');
  return parts.length === 0 ? undefined : parts.join(' ');
}

/** What a choice of packages takes. A file two of them need counts once. */
export interface Size {
  files: number;
  /** bytes to download */
  download: number;
  /** bytes on the new firmware's storage: the files, then what's in them */
  storage: number;
}

export function sizeOf(plan: Plan, picked: ReadonlySet<string>): Size {
  const files = new Set(plan.packages.filter((p) => p.state === 'ready' && picked.has(p.name)).flatMap((p) => p.needs));
  let download = 0;
  let unpacked = 0;
  for (const at of files) {
    const file = plan.files[at];
    download += file?.size ?? 0;
    unpacked += file?.installed ?? 0;
  }
  return { files: files.size, download, storage: download + unpacked };
}

/** What there isn't enough of for `size`; undefined when it fits. */
export function shortOf(plan: Plan, size: Size): 'memory' | 'storage' | undefined {
  if (size.download > plan.room.memory) return 'memory';
  if (size.storage > plan.room.storage) return 'storage';
  return undefined;
}

/** A package that can be brought along without a decision: there's nothing to know about it first. */
const plain = (p: PlanPackage): boolean => p.state === 'ready' && p.ask === null;

/**
 * The packages picked to start with: those chosen before (a download that
 * was started), or every plain one, as long as they fit.
 */
export function firstPicks(plan: Plan, transfer: Transfer | null): Set<string> {
  const before = transfer?.packages.map((p) => p.name) ?? [];
  const picks = new Set<string>();
  for (const p of plan.packages) {
    if (before.length > 0 ? !(before.includes(p.name) && p.state === 'ready') : !plain(p)) continue;
    picks.add(p.name);
    if (before.length === 0 && shortOf(plan, sizeOf(plan, picks)) !== undefined) picks.delete(p.name);
  }
  return picks;
}

export interface Groups {
  /** can be downloaded, picked to start with */
  offered: PlanPackage[];
  /** can be downloaded, but it isn't quite what's installed now */
  ask: PlanPackage[];
  /** can't be had */
  out: PlanPackage[];
  /** their software source couldn't be read */
  unknown: PlanPackage[];
  /** in the new firmware already */
  included: PlanPackage[];
}

export function groupsOf(plan: Plan): Groups {
  return {
    offered: plan.packages.filter(plain),
    ask: plan.packages.filter((p) => p.state === 'ready' && p.ask !== null),
    out: plan.packages.filter((p) => p.state === 'unavailable'),
    unknown: plan.packages.filter((p) => p.state === 'unknown'),
    included: plan.packages.filter((p) => p.state === 'included'),
  };
}

/** The packages picked now: the page's first picks, with what the user has changed since. */
export function picksOf(plan: Plan, transfer: Transfer | null, edits: ReadonlyMap<string, boolean>): Set<string> {
  const picks = firstPicks(plan, transfer);
  for (const p of plan.packages) {
    const edit = edits.get(p.name);
    if (edit === undefined || p.state !== 'ready') continue;
    if (edit) picks.add(p.name);
    else picks.delete(p.name);
  }
  return picks;
}

/** Whether what was downloaded is exactly what's picked. */
export function downloaded(status: Status, picks: ReadonlySet<string>): boolean {
  const here = status.transfer?.packages ?? [];
  return (
    status.stage === 'downloaded' && here.length === picks.size && here.every((p) => p.state === 'done' && picks.has(p.name))
  );
}

/** What the image's own packages change, summed up: drivers move with the kernel, so they're only counted. */
export interface ChangeList {
  updated: Change[];
  added: Change[];
  removed: Change[];
  /** kernel modules that only moved with the kernel */
  drivers: number;
}
export interface Change {
  name: string;
  now: string | null;
  next: string | null;
}

export function sumUp(changes: readonly Change[]): ChangeList {
  const both = changes.filter((c) => c.now !== null && c.next !== null);
  const driver = (c: Change): boolean => c.name.startsWith('kmod-') || c.name === 'kernel';
  return {
    updated: both.filter((c) => !driver(c)),
    added: changes.filter((c) => c.now === null),
    removed: changes.filter((c) => c.next === null),
    drivers: both.filter(driver).length,
  };
}

/** The added packages that are here now and won't be on the new firmware, by name. */
export function leftBehind(plan: Plan, brought: ReadonlySet<string>): string[] {
  return plan.packages.filter((p) => p.now !== null && p.state !== 'included' && !brought.has(p.name)).map((p) => p.name);
}

/** The edits that pick exactly `names`, whatever the page would pick itself. */
export const exactly = (plan: Plan, names: readonly string[]): Map<string, boolean> =>
  new Map(plan.packages.map((p) => [p.name, names.includes(p.name)]));

/** What to know about a package before picking it. */
export function askText(ask: NonNullable<PlanPackage['ask']>): string {
  switch (ask) {
    case 'feed':
      return tx('upgrade', 'model.youAskedForItFromOneSoftware');
    case 'version':
      return tx('upgrade', 'model.youAskedForOneVersionThisTakes');
    case 'file':
      return tx('upgrade', 'model.youInstalledItFromAFileThis');
    case 'interrupted':
      return tx('upgrade', 'model.theRouterRestartedTwiceWhileTheLast');
  }
}

/** Why a package can't come along, or didn't install. `kernel`: the new firmware's. */
export function reasonText(reason: Reason | null, kernel?: string | null): string {
  switch (reason) {
    case 'not_in_feeds':
      return tx('upgrade', 'model.noneOfTheNewFirmwaresSoftwareSources');
    case 'kernel':
      return tx('upgrade', 'model.noBuildForTheNewFirmwaresKernel', {
        value: kernel === null || kernel === undefined ? '' : ` (${kernel})`,
      });
    case 'needs':
      return tx('upgrade', 'model.somethingItNeedsIsntAvailableForThe');
    case 'conflict':
      return tx('upgrade', 'model.itDoesntGoWithThePackageVersions');
    case 'feed':
      return tx('upgrade', 'model.itsSoftwareSourceCouldntBeReadSo');
    case 'download':
      return tx('upgrade', 'model.theDownloadDidntFinishCheckTheRouters');
    case 'damaged':
      return tx('upgrade', 'model.theFileIsntTheOneItsSigned');
    case 'space':
      return tx('upgrade', 'model.theRouterRanOutOfRoom');
    case 'interrupted':
      return tx('upgrade', 'model.theRouterRestartedTwiceWhileInstallingIt');
    case 'setup':
      return tx('upgrade', 'model.installedButItsOwnSetupReportedAn');
    case 'apk':
    case null:
      return tx('upgrade', 'model.theRoutersPackageManagerCouldntSay');
  }
}

export interface Words {
  title: string;
  text: string;
}

/** What stopped a step, and what to do about it. */
export function problemText(code: Problem['code']): Words {
  switch (code) {
    case 'offline':
      return {
        title: tx('upgrade', 'model.couldntReachGitHub'),
        text: tx('upgrade', 'model.checkTheRoutersInternetConnectionAndIts'),
      };
    case 'answer':
      return {
        title: tx('upgrade', 'model.thatWasntGitHubsAnswer'),
        text: tx('upgrade', 'model.aNetworkThatAsksYouToSign'),
      };
    case 'limit':
      return {
        title: tx('upgrade', 'model.gitHubAsksYouToWait'),
        text: tx('upgrade', 'model.itHasHadManyRequestsFromYour'),
      };
    case 'no_release':
      return { title: tx('upgrade', 'model.nothingToDownload'), text: tx('upgrade', 'model.noPublishedReleaseHasAFileFor') };
    case 'cut':
      return { title: tx('upgrade', 'model.theDownloadStoppedEarly'), text: tx('upgrade', 'model.nothingWasKeptTryAgain') };
    case 'checksum':
      return {
        title: tx('upgrade', 'model.theFileIsntTheOneThatWas'),
        text: tx('upgrade', 'model.itsSHA256DoesntMatchSoThe'),
      };
    case 'signature':
      return {
        title: tx('upgrade', 'model.thisReleaseIsntSignedByMilkFlint'),
        text: tx('upgrade', 'model.itsSignatureIsMissingOrIsntMilkFlints'),
      };
    case 'memory':
      return {
        title: tx('upgrade', 'model.notEnoughFreeMemory'),
        text: tx('upgrade', 'model.restartTheRouterToFreeSomeThen'),
      };
    case 'storage':
      return {
        title: tx('upgrade', 'model.notEnoughStorage'),
        text: tx('upgrade', 'model.pickFewerPackagesTheNewFirmwareWouldnt'),
      };
    case 'packages':
      return {
        title: tx('upgrade', 'model.aDownloadedPackageIsMissingOrChanged'),
        text: tx('upgrade', 'model.theRouterChecksThemOnceMoreBefore'),
      };
    case 'flash':
      return {
        title: tx('upgrade', 'model.theUpgradeStoppedBeforeItBegan'),
        text: tx('upgrade', 'model.theFirmwareWasntInstalledAndNothingWas'),
      };
    case 'feed':
      return {
        title: tx('upgrade', 'model.couldntReadThePackageLists'),
        text: tx('upgrade', 'model.soItIsntKnownWhichPackagesCan'),
      };
    case 'database':
    case 'lock':
      return {
        title: tx('upgrade', 'model.couldntReadYourPackages'),
        text: tx('upgrade', 'model.theRoutersPackageListDidntOpenSo'),
      };
    case 'busy':
      return {
        title: tx('upgrade', 'model.theRouterIsBusy'),
        text: tx('upgrade', 'model.packagesAreBeingInstalledOrAnUpgrade'),
      };
    case 'no_image':
      return { title: tx('upgrade', 'model.theImageIsGone'), text: tx('upgrade', 'model.theRoutersMemoryIsEmptiedWhenIt') };
    case 'image':
      return {
        title: tx('upgrade', 'model.theRouterWontInstallThisImage'),
        text: tx('upgrade', 'model.itFailedTheRoutersChecksChooseAnother'),
      };
    case 'missing':
      return {
        title: tx('upgrade', 'model.thatChoiceIsntPossibleAnyMore'),
        text: tx('upgrade', 'model.checkTheImageAgainToSeeWhat'),
      };
  }
}

/** An error a call ended with: the router said no, and why. */
export class RefusedError extends Error {
  readonly code: Problem['code'];
  constructor(code: Problem['code'], text = `${problemText(code).title}. ${problemText(code).text}`) {
    super(text);
    this.code = code;
  }
}

/** "3 packages", "1 package". */
export const count = (n: number, one: 'package' | 'driver'): string =>
  tx('upgrade', one === 'package' ? 'model.packages' : 'model.drivers', { count: n });

/** How the last upgrade's packages got on. */
export interface Tally {
  installed: number;
  failed: LastUpgrade['packages'];
  waiting: number;
  total: number;
}

export function tally(last: LastUpgrade): Tally {
  return {
    installed: last.packages.filter((p) => p.state === 'installed').length,
    failed: last.packages.filter((p) => p.state === 'failed'),
    waiting: last.packages.filter((p) => p.state === 'waiting' || p.state === 'installing').length,
    total: last.packages.length,
  };
}

/** Whether there's anything about the last upgrade left to show. */
export function worthShowing(last: LastUpgrade | null | undefined): last is LastUpgrade {
  return last !== null && last !== undefined && !last.seen && (last.packages.length > 0 || last.later.length > 0);
}
