import { tx } from '@/i18n/core';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import { problemText, RefusedError } from '../upgrade/model';

export type PackageStatus = MilkflintReply<'milkflint.upgrade', 'package_status'>;
export type PackageRow = PackageStatus['missing'][number];

export function getPackageStatus(): Promise<PackageStatus> {
  return call('milkflint.upgrade', 'package_status', {});
}

type Code = NonNullable<PackageStatus['error']>;

/** Where installing words it otherwise than an upgrade does. */
const errors: Partial<Record<Code, string>> = {
  get feed(): string {
    return tx('packages', 'api.theRouterCouldntReadItsPackageLists');
  },
  get lock(): string {
    return tx('packages', 'api.anotherPackageInstallIsRunningTryAgain');
  },
  get database(): string {
    return tx('packages', 'api.theRoutersPackageListDidntOpenTry');
  },
  get missing(): string {
    return tx('packages', 'api.thesePackagesArentOnTheListAny');
  },
};

/** Why packages couldn't be installed (or read), and what to do about it. */
export function packageError(code: Code): string {
  return errors[code] ?? problemText(code).text;
}

async function listed(reply: Promise<{ done: boolean }>): Promise<void> {
  const { done } = await reply;
  if (!done) throw new Error(tx('packages', 'api.theRouterCouldntChangeTheListTry'));
}

/** These aren't wanted back: off the list of what upgrades couldn't bring, or never on it once the next one takes them away. */
export function forgetPackages(names: string[]): Promise<void> {
  return listed(call('milkflint.upgrade', 'forget', { names }));
}

/** Have the next upgrade put these on the list after all. */
export function rememberPackages(names: string[]): Promise<void> {
  return listed(call('milkflint.upgrade', 'remember', { names }));
}

/** Have the router install these from its software sources: only names an upgrade left behind. */
export async function restorePackages(names: string[]): Promise<void> {
  const { started, error } = await call('milkflint.upgrade', 'restore_packages', { names });
  if (!started) throw new RefusedError(error ?? 'busy', packageError(error ?? 'busy'));
}
