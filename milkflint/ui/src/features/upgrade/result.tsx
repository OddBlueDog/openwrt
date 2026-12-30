import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// How the last upgrade went: whether the router restarted into it, and how
// the packages brought along are getting on. It stays until the user has
// seen it (Done); what an upgrade couldn't bring is still on System > Packages.
import { Link } from '@tanstack/react-router';
import { CheckCircle2Icon, LoaderCircleIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Progress } from '@/components/ui/progress';
import { formatDuration, listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { packageError } from '../packages/api';
import { useRestorePackages } from '../packages/queries';
import { errorMessage } from '@/lib/utils';
import { count, type LastUpgrade, reasonText, type Status, tally } from './model';
import { type Progressing, StateIcon } from './parts';
import { useDismissLast } from './queries';

export interface Outcome {
  restarted: boolean;
  /** seconds */
  uptime: number;
}

const outcomes: Record<LastUpgrade['packages'][number]['state'], Progressing> = {
  waiting: 'waiting',
  installing: 'working',
  installed: 'done',
  failed: 'failed',
};

interface Row {
  name: string;
  state: Progressing;
  text?: string;
}

function rowsOf(last: LastUpgrade, retrying: string | null): Row[] {
  const rows: Row[] = [
    ...last.packages.map((p) => ({
      name: p.name,
      state: outcomes[p.state],
      ...(p.state === 'failed' || p.reason !== null ? { text: reasonText(p.reason) } : {}),
    })),
    ...last.later.map((p) => ({ name: p.name, state: 'failed' as const, text: reasonText(p.reason) })),
  ];
  return rows.map((r) => (r.name === retrying ? { name: r.name, state: 'working' } : r));
}

function Brought({ last, installing, retry }: { last: LastUpgrade; installing: boolean; retry: Status['retry'] }): ReactElement {
  const { installed, failed, total } = tally(last);
  const left = failed.length + last.later.length;
  const restore = useRestorePackages();
  const dismiss = useDismissLast();
  const retrying = retry.busy;
  const missing = [...failed, ...last.later].map((p) => p.name);
  // tried again from here, and still not in
  const still = retrying || retry.error !== null ? [] : missing.filter((name) => retry.failed.includes(name));
  const title = !last.finished
    ? installing
      ? tx('upgrade', 'result.installingYourPackagesOfDone', { installed: String(installed), total: String(total) })
      : tx('upgrade', 'result.yourPackagesAreWaitingToBeInstalled')
    : left === 0
      ? tx('upgrade', 'result.restored', { count: total })
      : total === 0
        ? tx('upgrade', 'result.couldntComeAlong', { value: count(left, 'package') })
        : tx('upgrade', 'result.installedPackages', { installed, count: installed + left });
  return (
    <div className="flex flex-col gap-4">
      <div role="status">
        <Note
          tone={!last.finished ? 'info' : left === 0 ? 'success' : 'warning'}
          icon={
            !last.finished ? (
              <LoaderCircleIcon className="animate-spin" />
            ) : left === 0 ? (
              <CheckCircle2Icon />
            ) : (
              <TriangleAlertIcon />
            )
          }
          title={title}
        >
          {!last.finished
            ? tx('upgrade', 'result.theRouterWorksAsNormalMeanwhileAnd')
            : left > 0
              ? tx('upgrade', 'result.tryingAgainDownloadsThemFromTheInternet')
              : undefined}
        </Note>
      </div>
      {!last.finished && (
        <Progress
          value={total === 0 ? 0 : ((installed + failed.length) / total) * 100}
          aria-label={tx('upgrade', 'result.packagesInstalled')}
        />
      )}
      <ul className="flex flex-col divide-y border-t text-sm">
        {rowsOf(last, retry.current).map((r) => (
          <li key={r.name} className="flex items-start gap-2.5 py-2.5">
            <StateIcon
              state={r.state}
              words={{
                waiting: tx('upgrade', 'parts.waiting'),
                working: tx('upgrade', 'result.installing'),
                done: tx('upgrade', 'result.installed'),
                failed: tx('upgrade', 'result.notInstalled'),
              }}
            />
            <span className="flex min-w-0 flex-col gap-0.5">
              <span className="font-medium break-all">{r.name}</span>
              {r.text !== undefined && <span className="text-muted-foreground">{r.text}</span>}
            </span>
          </li>
        ))}
      </ul>
      {(restore.isError || dismiss.isError || retry.error !== null) && (
        <p role="alert" className="text-sm text-destructive">
          {retry.error === null ? errorMessage(restore.error ?? dismiss.error) : packageError(retry.error)}
        </p>
      )}
      {still.length > 0 && (
        <p role="alert" className="text-sm text-destructive">
          <T
            ns="upgrade"
            k="result.thatDidntWorkEitherStillInstalledThe"
            values={{
              names: listText(still),
              count: still.length,
            }}
          />
        </p>
      )}
      {last.finished && (
        <div className="flex flex-col-reverse gap-2 sm:flex-row sm:items-center sm:justify-end">
          {left > 0 && (
            <p className="text-sm text-muted-foreground sm:mr-auto">
              {tx('upgrade', 'result.theyStayOn')}{' '}
              <Link {...pageLink('packages')} className="font-medium link">
                {tx('upgrade', 'result.systemPackages')}
              </Link>
              .
            </p>
          )}
          <Button
            variant={left > 0 ? 'ghost' : 'outline'}
            disabled={retrying || dismiss.isPending}
            onClick={() => {
              dismiss.mutate();
            }}
          >
            {tx('upgrade', 'parts.done2')}
          </Button>
          {left > 0 && (
            <Button
              variant="outline"
              disabled={retrying || restore.isPending}
              onClick={() => {
                restore.mutate(missing);
              }}
            >
              {retrying ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon />}
              {retrying
                ? tx('upgrade', 'result.installing2')
                : left === 1
                  ? tx('upgrade', 'result.tryItAgain')
                  : tx('upgrade', 'result.tryThemAgain')}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

export function LastUpgradeCard({
  outcome,
  running,
  last,
  installing,
  retry,
}: {
  outcome: Outcome | undefined;
  /** what runs now, by name */
  running: string | undefined;
  last: LastUpgrade | undefined;
  installing: boolean;
  retry: Status['retry'] | undefined;
}): ReactElement | null {
  if (outcome === undefined && last === undefined) return null;
  return (
    <Card>
      <CardContent className="flex flex-col gap-4">
        {outcome?.restarted === false ? (
          <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'outcome.notRestarted.title')}>
            {tx('upgrade', 'result.soTheNewFirmwareWasntInstalledAnd')}{' '}
            <Link {...pageLink('logs')} className="font-medium link">
              {tx('upgrade', 'result.systemLog')}
            </Link>
            {carryOn(tx('upgrade', 'result.maySayWhatStoppedIt'))}
          </Note>
        ) : (
          <Note tone="success" icon={<CheckCircle2Icon />} title={tx('upgrade', 'outcome.finished.title')}>
            {outcome === undefined
              ? tx('upgrade', 'result.theRouterRuns')
              : tx('upgrade', 'result.theRouterRestartedAgoAndRuns', { value: formatDuration(outcome.uptime) })}{' '}
            {running ?? tx('upgrade', 'result.theNewFirmware')}.
          </Note>
        )}
        {last !== undefined && retry !== undefined && <Brought last={last} installing={installing} retry={retry} />}
      </CardContent>
    </Card>
  );
}
