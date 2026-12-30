import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The Packages page: what the user added to the firmware, and what the last
// upgrade couldn't bring along, to install again from here. Upgrading takes
// packages along by itself (../upgrade).
import { Link } from '@tanstack/react-router';
import { ExternalLinkIcon, LoaderCircleIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardFooter } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { count, reasonText } from '../upgrade/model';
import { packageError, type PackageStatus } from './api';
import { packageStatusQuery, useForgetPackages, useRestorePackages } from './queries';

/** What an upgrade left behind: pick, then install. Nothing is picked for the user, and nothing installs by itself. */
function Missing({ data }: { data: PackageStatus }): ReactElement {
  const action = useRestorePackages();
  const forget = useForgetPackages();
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const { missing, progress, luci } = data;
  const busy = progress.busy || action.isPending || forget.isPending;
  const names = missing.map((p) => p.name).filter((n) => picked.has(n));
  const all = names.length === missing.length;
  const failed = missing.filter((p) => progress.failed.includes(p.name));
  return (
    <Card>
      <CardHeading
        title={tx('packages', 'page.leftBehindByAnUpgrade')}
        status={
          luci ? tx('packages', 'page.fromTheListLuCISavedItCan') : tx('packages', 'page.anUpgradeCouldntBringTheseTheNext')
        }
      />
      <CardContent className="flex flex-col gap-3">
        <div role="status" className="empty:hidden">
          {progress.busy ? (
            <Note
              tone="info"
              icon={<LoaderCircleIcon className="animate-spin" />}
              title={
                progress.current === null
                  ? tx('packages', 'page.readingThePackageLists')
                  : tx('packages', 'page.installing', { current: progress.current })
              }
            >
              {tx('packages', 'page.youCanLeaveThisPageTheRouter')}
            </Note>
          ) : progress.error !== null || failed.length > 0 ? (
            <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('packages', 'page.somePackagesCouldntBeInstalled')}>
              {progress.error !== null
                ? packageError(progress.error)
                : failed.every((p) => p.reason !== null)
                  ? tx('packages', 'page.theReasonIsUnderEachOne')
                  : tx('packages', 'page.checkTheRoutersInternetConnectionAndIts')}
            </Note>
          ) : null}
        </div>
        {missing.length > 1 && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
            <label className="flex cursor-pointer items-center gap-3 py-1.5 font-medium">
              <input
                type="checkbox"
                className="size-4 accent-primary"
                disabled={busy}
                ref={(el) => {
                  if (el !== null) el.indeterminate = names.length > 0 && !all;
                }}
                checked={all}
                onChange={(e) => {
                  setPicked(new Set(e.target.checked ? missing.map((p) => p.name) : []));
                }}
              />
              {tx('packages', 'page.selectAll')}
            </label>
            <span className="text-muted-foreground tabular">
              <T ns="packages" k="page.ofSelected" values={{ length: names.length, length2: missing.length }} />
            </span>
          </div>
        )}
        <ul className="max-h-96 divide-y overflow-y-auto border-t">
          {missing.map((p) => (
            <li key={p.name}>
              <label className="flex cursor-pointer items-start gap-3 py-2.5 text-sm">
                <input
                  type="checkbox"
                  className="mt-0.5 size-4 shrink-0 accent-primary"
                  disabled={busy}
                  checked={picked.has(p.name)}
                  onChange={(e) => {
                    const next = new Set(picked);
                    if (e.target.checked) next.add(p.name);
                    else next.delete(p.name);
                    setPicked(next);
                  }}
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="font-medium break-all">{p.name}</span>
                  {p.reason !== null && <span className="text-muted-foreground">{reasonText(p.reason)}</span>}
                </span>
                {p.name === progress.current ? (
                  <Badge variant="info">{tx('packages', 'page.installing2')}</Badge>
                ) : progress.failed.includes(p.name) ? (
                  <Badge variant="warning">{tx('packages', 'page.failed')}</Badge>
                ) : null}
              </label>
            </li>
          ))}
        </ul>
        {(action.isError || forget.isError) && (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(action.error ?? forget.error)}
          </p>
        )}
      </CardContent>
      <CardFooter className="flex-wrap justify-between">
        <p className="text-sm text-muted-foreground">{tx('packages', 'page.theirServicesMayStartByThemselves')}</p>
        <div className="flex w-full flex-col-reverse gap-2 sm:w-auto sm:flex-row">
          {/* LuCI's list isn't the router's to change */}
          {!luci && (
            <Button
              variant="ghost"
              disabled={busy || names.length === 0}
              onClick={() => {
                action.reset();
                forget.mutate(names);
              }}
            >
              {tx('packages', 'page.takeOffTheList')}
            </Button>
          )}
          <Button
            disabled={busy || names.length === 0}
            onClick={() => {
              forget.reset();
              action.mutate(names);
            }}
          >
            {names.length === 0
              ? tx('packages', 'page.install')
              : tx('packages', 'page.install2', { value: count(names.length, 'package') })}
          </Button>
        </div>
      </CardFooter>
    </Card>
  );
}

function Added({ data }: { data: PackageStatus }): ReactElement {
  const [filter, setFilter] = useState('');
  const { added, known, progress } = data;
  const long = added.length > 6;
  const shown = long ? added.filter((p) => p.name.toLowerCase().includes(filter.trim().toLowerCase())) : added;
  return (
    <Card>
      <CardHeading
        title={tx('packages', 'page.addedByYou')}
        description={tx('packages', 'page.whatYouInstalledOnTopOfThe')}
        action={
          long && (
            <Input
              className="w-48"
              type="search"
              placeholder={tx('packages', 'page.filterPackages')}
              aria-label={tx('packages', 'page.filterPackages')}
              value={filter}
              onChange={(e) => {
                setFilter(e.target.value);
              }}
            />
          )
        }
      />
      <CardContent>
        {!known ? (
          <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('packages', 'page.cantTellWhichPackagesYouAdded')}>
            {tx('packages', 'page.theRouterCouldntReadTheListOf')}
          </Note>
        ) : added.length === 0 ? (
          <p className="text-sm text-muted-foreground">{tx('packages', 'page.noAddedPackagesAreInstalled')}</p>
        ) : shown.length === 0 ? (
          <p className="text-sm text-muted-foreground">{tx('packages', 'page.noMatchingPackages')}</p>
        ) : (
          <ul className="divide-y">
            {shown.map((p) => (
              <li
                key={p.name}
                className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 py-2.5 text-sm first:pt-0 last:pb-0"
              >
                <span className="flex min-w-0 flex-col gap-0.5">
                  <span className="font-medium break-all">{p.name}</span>
                  {progress.failed.includes(p.name) && <span className="text-muted-foreground">{reasonText('setup')}</span>}
                </span>
                <span className="font-mono text-xs break-all text-muted-foreground">{p.version}</span>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}

function PackageLists({ data }: { data: PackageStatus }): ReactElement {
  return (
    <div className="flex flex-col gap-4">
      {data.installing ? (
        <Card>
          <CardContent>
            <Note
              tone="info"
              icon={<LoaderCircleIcon className="animate-spin" />}
              title={tx('packages', 'page.puttingYourPackagesBack')}
            >
              {tx('packages', 'page.theRouterIsInstallingTheOnesThe')}{' '}
              <Link {...pageLink('upgrade')} className="font-medium link">
                {tx('packages', 'page.seeHowItsGoing')}
              </Link>
            </Note>
          </CardContent>
        </Card>
      ) : (
        data.missing.length > 0 && <Missing data={data} />
      )}
      <Added data={data} />
      <p className="text-sm text-muted-foreground">
        <T
          ns="packages"
          k="page.upgrade"
          values={{
            link: (text) => (
              <Link {...pageLink('upgrade')} className="font-medium link">
                {text}
              </Link>
            ),
          }}
        />
      </p>
    </div>
  );
}

export function PackagesPage(): ReactElement {
  const status = useLive(packageStatusQuery());
  return (
    <>
      <PageHeader
        title={tx('packages', 'page.packages')}
        description={tx('packages', 'page.seeWhatYouAddedAndInstallAgain')}
        actions={
          <>
            <Button variant="outline" onClick={status.refresh}>
              <RefreshCwIcon />
              {tx('packages', 'page.refresh')}
            </Button>
            <Button asChild variant="outline">
              <a href="/cgi-bin/luci/admin/system/package-manager" target="_blank" rel="noreferrer">
                {tx('packages', 'page.browseInLuCI')}
                <ExternalLinkIcon />
              </a>
            </Button>
          </>
        }
      />
      {status.error !== undefined && <LoadError error={status.error} retry={status.refresh} />}
      {status.loading && <FormSkeleton />}
      {status.data !== undefined &&
        (status.data.error === null ? (
          <PackageLists data={status.data} />
        ) : (
          <LoadError error={new Error(packageError(status.data.error))} retry={status.refresh} />
        ))}
    </>
  );
}
