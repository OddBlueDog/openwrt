import { tx } from '@/i18n/core';
// The Upgrade page: one way through, in four steps. Get an image (from
// MilkFlint's releases or this device), see what would happen, download the
// packages that come along, install. The router keeps where it is
// (milkflint.upgrade status), so a reload or a lost connection changes
// nothing; until the last button, nothing is installed.
import { useQuery } from '@tanstack/react-query';
import { TriangleAlertIcon } from 'lucide-react';
import { Fragment, type ReactElement, useEffect, useRef, useState } from 'react';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { LoadError } from '@/components/page-states';
import { Card, CardContent } from '@/components/ui/card';
import { Skeleton } from '@/components/ui/skeleton';
import { type Board, firmwareName } from '@/lib/api/system';
import { useLive } from '@/lib/query/use-live';
import type { RestartPhase } from '../backup-reset/api';
import { useImageArrival } from './arrival';
import { useImageSteps } from './image-steps';
import { type Going, Upgrading } from './install';
import { erasedText } from './keep';
import { shortName, type Status, worthShowing } from './model';
import { type Screen, StepHeading, Steps } from './parts';
import { upgradeQueries, useStartUpgrade } from './queries';
import { LastUpgradeCard, type Outcome } from './result';
import { FirmwareStrip } from './strip';
import { useRestart } from './use-restart';
import { useStepFocus } from './use-step-focus';

/** When Install was pressed (ms since 1970), kept over the reload so the page can tell how it went. */
const STARTED_KEY = 'milkflint.upgrade-started';

const started = {
  read: (): number => {
    try {
      return Number(sessionStorage.getItem(STARTED_KEY) ?? NaN);
    } catch {
      return NaN; // storage blocked: nothing to report
    }
  },
  write: (since: number | undefined): void => {
    try {
      if (since === undefined) sessionStorage.removeItem(STARTED_KEY);
      else sessionStorage.setItem(STARTED_KEY, String(since));
    } catch {
      // no report after the reload, the upgrade still runs
    }
  },
};

/**
 * After an upgrade's reload (and signing in again): did the router restart?
 * If it was up for longer than since Install, it didn't. `settled`: no
 * upgrade is under way, so there's something to say.
 */
function useOutcome(settled: boolean): Outcome | undefined {
  const [since] = useState(started.read);
  const info = useQuery({ ...upgradeQueries.info(), enabled: settled && !Number.isNaN(since) });
  const uptime = info.data?.uptime;
  const [outcome, setOutcome] = useState<Outcome>();
  if (outcome === undefined && settled && uptime !== undefined && !Number.isNaN(since)) {
    setOutcome({ restarted: uptime < (info.dataUpdatedAt - since) / 1000, uptime });
  }
  useEffect(() => {
    if (outcome !== undefined) started.write(undefined);
  }, [outcome]);
  return outcome;
}

/** Whether the last upgrade came to nothing once sysupgrade had it. */
const hasStopped = (status: Status | undefined): boolean =>
  status?.problem?.code === 'flash' || status?.problem?.code === 'unrestored';

/** Handing the image over, and whether an upgrade is under way, whoever started it. */
function useInstall(status: Status | undefined, at: number | undefined) {
  const start = useStartUpgrade();
  const [asked, setAsked] = useState<Going>();
  // asked for since the router last said anything: it hasn't said no
  const pressed = started.read();
  const since = Math.max(start.data?.at ?? 0, Number.isNaN(pressed) ? 0 : pressed);
  const underWay = start.isPending || status?.stage === 'starting' || (status !== undefined && (at ?? 0) < since);
  const code = status?.problem?.code;
  const stopped = !underWay && hasStopped(status);
  // no answer came, and the router, still up with the image, knows of nothing: what it
  // says of its software sources is from before
  const missed =
    !underWay &&
    !stopped &&
    start.data?.lost === true &&
    status !== undefined &&
    status.image !== null &&
    (code === undefined || code === 'feed' || code === 'database');
  // what went wrong is said until something else is done with the image
  if (asked !== undefined && !underWay && (status?.image?.sha256 !== asked.sha256 || status.stage !== asked.stage)) {
    setAsked(undefined);
  }
  const over = stopped || missed;
  useEffect(() => {
    if (over) started.write(undefined);
  }, [over]);
  const install = (going: Going): void => {
    started.write(Date.now());
    setAsked(going);
    start.mutate(
      {
        keep: going.keep,
        force: going.force,
        packages: going.brings.length > 0,
        files: going.files.map(({ path, kind, target }) => ({ path, kind, target })),
        image: going.sha256,
        names: [...going.brings],
      },
      {
        onError: () => {
          started.write(undefined);
        },
      },
    );
  };
  const error =
    asked === undefined
      ? undefined
      : missed
        ? new Error(tx('upgrade', 'page.theRouterNeverGotTheRequestSo'))
        : (start.error ?? undefined);
  return { underWay, asked, install, error };
}

/** What to expect of the router while it's gone. `going`: what this page asked for, if it did. */
function about(going: Going | undefined): string {
  const usual = tx('upgrade', 'page.thisTakesAbout2MinutesTheLights');
  return going?.keep === false
    ? tx('upgrade', 'page.ifThisPageDoesntReloadByItself', { usual, value: erasedText(going.kind) })
    : tx('upgrade', 'page.thePageReloadsWhenTheRouterIs', { usual });
}

const UPGRADING: Pick<Screen, 'at' | 'title'> = {
  at: 3,
  get title(): string {
    return tx('upgrade', 'upgrading.title');
  },
};

export function UpgradePage(): ReactElement {
  const [phase, setPhase] = useState<RestartPhase>('starting');
  const gone = phase !== 'starting';
  const board: Board | undefined = useLive(upgradeQueries.board(gone)).data;
  const live = useLive(upgradeQueries.status(gone));
  const heading = useRef<HTMLHeadingElement>(null);
  const status = live.data;
  const { underWay, asked, install, error: installError } = useInstall(status, live.at);
  useRestart(underWay ? 'under way' : status === undefined ? undefined : 'stopped', setPhase);
  const outcome = useOutcome(status !== undefined && !underWay && !hasStopped(status));
  const arrival = useImageArrival(status);
  const steps = useImageSteps({ status, install, installError, heading });

  const screen: Screen | undefined = underWay
    ? {
        ...UPGRADING,
        about: about(asked),
        body: <Upgrading since={Number.isNaN(started.read()) ? undefined : started.read()} phase={phase} />,
      }
    : (arrival.screen ?? steps.screen);
  const title = screen?.title ?? '';
  const last = worthShowing(status?.last) ? status.last : undefined;
  useStepFocus(title, last !== undefined, heading);

  return (
    <>
      <PageHeader
        title={tx('upgrade', 'page.upgrade')}
        description={tx('upgrade', 'page.installANewFirmwareImageUpgradingFrom')}
      />
      <p role="status" className="sr-only">
        {title}
      </p>
      <div className="flex flex-col gap-4">
        {!underWay && (
          <LastUpgradeCard
            outcome={status?.stage === 'empty' ? outcome : undefined}
            running={shortName(status?.now) ?? firmwareName(board?.release)}
            last={last}
            installing={status?.installing === true}
            retry={status?.retry}
          />
        )}
        <FirmwareStrip board={board} now={status?.now} image={arrival.image} coming={arrival.coming} />
        {live.error !== undefined && status === undefined && <LoadError error={live.error} retry={live.refresh} />}
        {screen === undefined ? (
          live.error === undefined && <Skeleton className="h-72 rounded-xl" />
        ) : (
          <Card>
            <Steps at={screen.at} />
            <StepHeading ref={heading} title={screen.title}>
              {screen.about}
            </StepHeading>
            {/* a new step fades in; the animation restarts with its title */}
            <CardContent
              key={screen.title}
              className="flex animate-[mf-fade-in_var(--mf-duration-slow)_var(--mf-ease-standard)] flex-col gap-5"
            >
              <div role="status" className="empty:hidden">
                {live.error !== undefined && !underWay && (
                  <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'page.theRouterIsntAnswering')}>
                    {tx('upgrade', 'page.thisIsWhereItWasWhenIt')}
                  </Note>
                )}
              </div>
              {screen.body}
            </CardContent>
            {/* a step's buttons are its own: one pressed twice never becomes the next step's */}
            <Fragment key={`${screen.title} foot`}>{screen.foot}</Fragment>
          </Card>
        )}
      </div>
      {steps.dialog}
    </>
  );
}
