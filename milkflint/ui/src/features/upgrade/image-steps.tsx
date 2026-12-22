// The steps an image goes through once the router has looked at it: the
// review, the packages' download (and what to do when one fails) and the
// last question. What the user sets belongs to that image: another one
// starts afresh.
import { type ReactNode, type RefObject, useEffect, useState } from 'react';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { errorMessage } from '@/lib/utils';
import { Confirm, type Going } from './install';
import { keepChoice } from './keep';
import { count, downloaded, exactly, leftBehind, picksOf, RefusedError, shortOf, sizeOf, type Status } from './model';
import { ProblemNote, type Screen, StepFoot } from './parts';
import { useCancel, useDiscardImage, useDownload } from './queries';
import { Behind, ImageReport, Packages, Settings } from './review';
import { Downloading, Loads, Spinner } from './transfer';

/** What the user has set for this image; it goes with the image. */
interface Draft {
  sha256: string;
  keep?: boolean;
  force: boolean;
  edits: ReadonlyMap<string, boolean>;
  /** back at the review, though the download is done */
  back: boolean;
}

/** The steps an image goes through once it has been checked. */
export function useImageSteps({
  status,
  install,
  installError,
  heading,
}: {
  status: Status | undefined;
  install: (going: Going) => void;
  installError: Error | undefined;
  /** the step's title, for the keyboard when the button it was on is gone */
  heading: RefObject<HTMLElement | null>;
}): { screen: Screen | undefined; dialog: ReactNode } {
  const [draft, setDraft] = useState<Draft>();
  const [confirming, setConfirming] = useState<Going>();
  const [asked, setAsked] = useState(false);
  const discard = useDiscardImage();
  const cancel = useCancel();
  const download = useDownload();
  const image = status?.image;
  const stage = status?.stage;
  // the question is about one image at one step: once the router is anywhere else, it's gone
  if (asked && (confirming?.sha256 !== image?.sha256 || confirming?.stage !== stage)) setAsked(false);
  // nothing is remembered of an image that's gone, not even for the same file again
  if (draft !== undefined && (stage === 'empty' || stage === 'fetching')) setDraft(undefined);
  const { reset: resetDownload } = download;
  const { reset: resetCancel } = cancel;
  const { reset: resetDiscard } = discard;
  const sha256 = image?.sha256;
  useEffect(() => {
    // nor is what was refused with another one
    resetDownload();
    resetCancel();
    resetDiscard();
  }, [sha256, resetDownload, resetCancel, resetDiscard]);
  if (
    status === undefined ||
    image === null ||
    image === undefined ||
    !(stage === 'ready' || stage === 'downloading' || stage === 'downloaded')
  ) {
    return { screen: undefined, dialog: null };
  }

  const mine: Draft =
    draft?.sha256 === image.sha256 ? draft : { sha256: image.sha256, force: false, edits: new Map(), back: false };
  const change = (to: Partial<Draft>): void => {
    setDraft({ ...mine, ...to });
  };
  const { plan, transfer } = status;
  const chosen = transfer?.packages ?? [];
  const kernel = image.firmware?.kernel;
  const choice = keepChoice({
    running: status.now.distribution ?? undefined,
    image: image.name,
    distribution: image.firmware?.distribution,
    allowBackup: image.allow_backup,
  });
  // packages are only ever downloaded to come along with the settings
  const keep = choice.allowed && (mine.keep ?? (choice.keep || chosen.length > 0));
  const force = !image.valid && image.forceable && mine.force;
  const carries = keep && image.valid && image.carries && plan !== null;
  const picks = carries ? picksOf(plan, transfer, mine.edits) : new Set<string>();
  const failed = chosen.filter((p) => p.state === 'failed');
  const good = chosen.filter((p) => p.state === 'done').map((p) => p.name);
  const problem = status.problem;
  const stop =
    problem !== null && problem.code !== 'feed' && problem.code !== 'database' ? <ProblemNote problem={problem} /> : null;

  const ask = (names: readonly string[]): void => {
    setConfirming({
      sha256: image.sha256,
      stage,
      kind: choice.kind,
      keep,
      force,
      brings: [...names],
      behind: plan === null ? null : leftBehind(plan, new Set(names)),
    });
    setAsked(true);
  };
  const get = (names: readonly string[]): void => {
    download.mutate([...names], {
      // not before the router has begun: until then, this is where it is
      onSuccess: () => {
        setDraft((was) => was && { ...was, back: false });
      },
    });
  };
  // the files are here, but one isn't what was downloaded any more
  const stale = problem?.code === 'packages';
  const another = (
    <Button
      variant="ghost"
      disabled={discard.isPending}
      onClick={() => {
        discard.mutate();
      }}
    >
      Choose another image
    </Button>
  );
  const errors = [installError, download.error, cancel.error, discard.error]
    // the router's own word on it says more
    .filter((e) => e !== undefined && e !== null && !(e instanceof RefusedError && e.code === problem?.code))
    .map(errorMessage);
  const alerts = (
    <>
      {stop}
      {errors.map((e) => (
        <p key={e} role="alert" className="text-sm text-destructive">
          {e}
        </p>
      ))}
    </>
  );
  const dialog =
    confirming === undefined ? null : (
      <Confirm
        open={asked}
        onOpenChange={setAsked}
        image={image}
        going={confirming}
        next={heading}
        onInstall={() => {
          setAsked(false);
          install(confirming);
        }}
      />
    );

  if (stage === 'downloading' && transfer !== null) {
    return {
      dialog,
      screen: {
        at: 2,
        title: 'Downloading your packages',
        about: 'From the new firmware’s own software sources, each checked against its signature.',
        body: <Downloading transfer={transfer} kernel={kernel} />,
        foot: (
          <StepFoot safety="The router carries on if you leave this page. Nothing is installed yet.">
            <Button
              variant="outline"
              disabled={cancel.isPending}
              onClick={() => {
                // the router drops the download; what was chosen stays chosen
                if (plan !== null)
                  change({
                    edits: exactly(
                      plan,
                      chosen.map((p) => p.name),
                    ),
                  });
                cancel.mutate();
              }}
            >
              Stop
            </Button>
          </StepFoot>
        ),
      },
    };
  }

  if (!mine.back && transfer !== null && failed.length > 0) {
    return {
      dialog,
      screen: {
        at: 2,
        title: `${count(failed.length, 'package')} couldn’t be downloaded`,
        about:
          good.length > 0 ? 'The others are here. Try again, or go on without what’s missing.' : 'Try again, or go on without.',
        body: (
          <div className="flex flex-col gap-4">
            {alerts}
            <Loads transfer={transfer} kernel={kernel} />
          </div>
        ),
        foot: (
          <StepFoot safety="The router is just as it was: nothing has been installed or removed.">
            <Button
              variant="ghost"
              onClick={() => {
                change({ back: true });
              }}
            >
              Change packages
            </Button>
            <Button
              variant="outline"
              disabled={download.isPending}
              onClick={() => {
                if (good.length === 0 || plan === null) {
                  ask([]);
                  return;
                }
                change({ edits: exactly(plan, good) });
                get(good);
              }}
            >
              {good.length > 0 ? `Go on without ${failed.length === 1 ? 'it' : 'them'}` : 'Install without packages…'}
            </Button>
            <Button
              disabled={download.isPending}
              onClick={() => {
                get(chosen.map((p) => p.name));
              }}
            >
              Try again
            </Button>
          </StepFoot>
        ),
      },
    };
  }

  const here = downloaded(status, picks);
  const review = (
    <Button
      variant="ghost"
      onClick={() => {
        change({ back: true });
      }}
    >
      Back to review
    </Button>
  );
  if (!mine.back && here && stale) {
    return {
      dialog,
      screen: {
        at: 2,
        title: 'Your packages need downloading again',
        body: alerts,
        foot: (
          <StepFoot safety="The router is just as it was: nothing has been installed or removed.">
            {review}
            <Button
              disabled={download.isPending}
              onClick={() => {
                get(good);
              }}
            >
              {download.isPending && <Spinner />}
              Download again
            </Button>
          </StepFoot>
        ),
      },
    };
  }
  if (!mine.back && here && transfer !== null) {
    return {
      dialog,
      screen: {
        at: 3,
        title: 'Ready to install',
        about: `Your ${good.length === 1 ? 'package is' : `${String(good.length)} packages are`} on the router, checked and waiting.`,
        body: (
          <div className="flex flex-col gap-4">
            {alerts}
            <Loads transfer={transfer} kernel={kernel} />
          </div>
        ),
        foot: (
          <StepFoot safety="Nothing has been installed yet. The next button asks you once more.">
            {review}
            <Button
              onClick={() => {
                ask(good);
              }}
            >
              Install…
            </Button>
          </StepFoot>
        ),
      },
    };
  }

  const leaves = keep && (plan === null || (carries && plan.packages.some((p) => p.state === 'ready' || p.state === 'unknown')));
  const fits = plan === null || shortOf(plan, sizeOf(plan, picks)) === undefined;
  return {
    dialog,
    screen: {
      at: 1,
      title: 'Review the upgrade',
      body: (
        <div className="flex flex-col gap-5">
          {alerts}
          <ImageReport image={image} />
          <div className="border-t">
            <Settings
              choice={choice}
              keep={keep}
              onKeep={(on) => {
                change({ keep: on });
              }}
            />
            {!image.valid && image.forceable && (
              <Field
                id="up-force"
                label="Install anyway"
                // a warning, so it shows in every theme
                status="Only if you know this image is right; a wrong image can stop the router from starting."
              >
                <Switch
                  id="up-force"
                  checked={force}
                  onCheckedChange={(on) => {
                    change({ force: on });
                  }}
                />
              </Field>
            )}
          </div>
          <section aria-labelledby="up-packages" className="flex flex-col gap-4 border-t pt-5">
            <h3 id="up-packages" className="text-sm font-semibold">
              Packages you added
            </h3>
            {plan !== null && !carries && plan.packages.length > 0 ? (
              <Behind
                plan={plan}
                why={
                  !keep
                    ? 'Erasing the settings leaves your packages behind too.'
                    : !image.valid
                      ? 'Packages only come along with an image that passes the router’s checks.'
                      : 'This firmware can’t take packages along: older MilkFlint versions and other firmware don’t know how.'
                }
              />
            ) : (
              <Packages
                plan={plan}
                problem={problem !== null && (problem.code === 'feed' || problem.code === 'database') ? problem : null}
                kernel={kernel}
                picks={picks}
                onPick={(names, on) => {
                  change({ edits: new Map([...mine.edits, ...names.map((n) => [n, on] as const)]) });
                }}
              />
            )}
          </section>
        </div>
      ),
      foot: (
        <StepFoot safety="Nothing has been installed yet. You can leave this page and come back: the router keeps the image until it restarts.">
          {another}
          {picks.size > 0 && (!here || stale) ? (
            <Button
              disabled={!fits || download.isPending}
              onClick={() => {
                get([...picks]);
              }}
            >
              {download.isPending && <Spinner />}
              Download {count(picks.size, 'package')}
            </Button>
          ) : here && picks.size > 0 ? (
            <Button
              onClick={() => {
                change({ back: false });
              }}
            >
              Continue
            </Button>
          ) : (
            <Button
              // packages could come along, or might: going without them isn't the way the page points
              variant={leaves ? 'outline' : 'default'}
              disabled={!image.valid && !force}
              onClick={() => {
                ask([]);
              }}
            >
              {leaves ? 'Install without packages…' : 'Install…'}
            </Button>
          )}
        </StepFoot>
      ),
    },
  };
}
