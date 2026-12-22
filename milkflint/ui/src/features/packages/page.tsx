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
        title="Left behind by an upgrade"
        status={
          luci
            ? 'From the list LuCI saved. It can name packages that others brought in, so pick only the ones you use.'
            : 'An upgrade couldn’t bring these. The next one tries again, or pick what to install now from the router’s software sources.'
        }
      />
      <CardContent className="flex flex-col gap-3">
        <div role="status" className="empty:hidden">
          {progress.busy ? (
            <Note
              tone="info"
              icon={<LoaderCircleIcon className="animate-spin" />}
              title={progress.current === null ? 'Reading the package lists…' : `Installing ${progress.current}…`}
            >
              You can leave this page: the router carries on.
            </Note>
          ) : progress.error !== null || failed.length > 0 ? (
            <Note tone="warning" icon={<TriangleAlertIcon />} title="Some packages couldn’t be installed">
              {progress.error !== null
                ? packageError(progress.error)
                : failed.every((p) => p.reason !== null)
                  ? 'The reason is under each one.'
                  : 'Check the router’s internet connection and its free space, then try again.'}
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
              Select all
            </label>
            <span className="text-muted-foreground tabular">
              {names.length} of {missing.length} selected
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
                  <Badge variant="info">Installing</Badge>
                ) : progress.failed.includes(p.name) ? (
                  <Badge variant="warning">Failed</Badge>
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
        <p className="text-sm text-muted-foreground">Their services may start by themselves.</p>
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
              Take off the list
            </Button>
          )}
          <Button
            disabled={busy || names.length === 0}
            onClick={() => {
              forget.reset();
              action.mutate(names);
            }}
          >
            {names.length === 0 ? 'Install' : `Install ${count(names.length, 'package')}`}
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
        title="Added by you"
        description="What you installed on top of the firmware. The packages these bring in for themselves aren’t listed."
        action={
          long && (
            <Input
              className="w-48"
              type="search"
              placeholder="Filter packages"
              aria-label="Filter packages"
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
          <Note tone="warning" icon={<TriangleAlertIcon />} title="Can’t tell which packages you added">
            The router couldn’t read the list of what came with the firmware.
          </Note>
        ) : added.length === 0 ? (
          <p className="text-sm text-muted-foreground">No added packages are installed.</p>
        ) : shown.length === 0 ? (
          <p className="text-sm text-muted-foreground">No matching packages.</p>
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
            <Note tone="info" icon={<LoaderCircleIcon className="animate-spin" />} title="Putting your packages back">
              The router is installing the ones the upgrade brought along.{' '}
              <Link {...pageLink('upgrade')} className="font-medium link">
                See how it’s going
              </Link>
            </Note>
          </CardContent>
        </Card>
      ) : (
        data.missing.length > 0 && <Missing data={data} />
      )}
      <Added data={data} />
      <p className="text-sm text-muted-foreground">
        A{' '}
        <Link {...pageLink('upgrade')} className="font-medium link">
          firmware upgrade
        </Link>{' '}
        that keeps your settings brings these along, wherever the new firmware has them.
      </p>
    </div>
  );
}

export function PackagesPage(): ReactElement {
  const status = useLive(packageStatusQuery());
  return (
    <>
      <PageHeader
        title="Packages"
        description="See what you added, and install again what an upgrade couldn’t bring."
        actions={
          <>
            <Button variant="outline" onClick={status.refresh}>
              <RefreshCwIcon />
              Refresh
            </Button>
            <Button asChild variant="outline">
              <a href="/cgi-bin/luci/admin/system/package-manager" target="_blank" rel="noreferrer">
                Browse in LuCI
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
