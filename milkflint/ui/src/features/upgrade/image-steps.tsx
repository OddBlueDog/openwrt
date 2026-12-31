import { tx } from '@/i18n/core';
// The steps an image goes through once the router has looked at it: the
// review, the packages' download (and what to do when one fails) and the
// last question. What the user sets belongs to that image: another one
// starts afresh.
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, type RefObject, useEffect, useState } from 'react';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { errorMessage } from '@/lib/utils';
import { Confirm, type Going } from './install';
import { keepChoice } from './keep';
import {
  changedPicks,
  count,
  downloaded,
  exactly,
  filePicks,
  filesShortOf,
  leftBehind,
  nameOf,
  type OwnFile,
  pathOf,
  pickedFiles,
  picksOf,
  RefusedError,
  shortOf,
  type Size,
  sizeOf,
  type Status,
} from './model';
import { OwnFiles } from './own-files';
import { ProblemNote, type Screen, StepFoot } from './parts';
import { upgradeQueries, useCancel, useDiscardImage, useDownload } from './queries';
import { Behind, ImageReport, Packages, Settings } from './review';
import { Downloading, Loads, Spinner } from './transfer';

/** What the user has set for this image; it goes with the image. */
interface Draft {
  sha256: string;
  keep?: boolean;
  force: boolean;
  edits: ReadonlyMap<string, boolean>;
  /** the user's own files, by path */
  files: ReadonlyMap<string, boolean>;
  /** back at the review, though the download is done */
  back: boolean;
  /** the user's own files picked as the review was left; undefined: this page hasn't shown it */
  reviewed?: readonly OwnFile[] | undefined;
  /** those of them that turned out not to be as they were, by path */
  changed: readonly string[];
}

const NO_PACKAGES: Size = { files: 0, download: 0, storage: 0 };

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
  // the files are looked at once more before the last question
  const [looking, setLooking] = useState(false);
  const discard = useDiscardImage();
  const cancel = useCancel();
  const download = useDownload();
  const image = status?.image;
  const stage = status?.stage;
  const reviewed = stage === 'ready' || stage === 'downloading' || stage === 'downloaded';
  const own = useQuery(upgradeQueries.ownFiles(reviewed ? image?.sha256 : undefined));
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
  if (status === undefined || image === null || image === undefined || !reviewed) {
    return { screen: undefined, dialog: null };
  }

  const mine: Draft =
    draft?.sha256 === image.sha256
      ? draft
      : { sha256: image.sha256, force: false, edits: new Map(), files: new Map(), back: false, changed: [] };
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
  // erased settings take the files with them, as the question says
  const files = keep ? filePicks(own.data, mine.files) : new Set<string>();
  const picked = pickedFiles(own.data, files);
  const lookingForFiles = keep && own.isPending;
  // files to choose from that this page hasn't shown: after a reload the choice is made again
  const unseen = keep && mine.reviewed === undefined && own.data?.known === true && own.data.files.length + own.data.more > 0;
  const sizeOfAll = (names: Iterable<string>): Size => (plan === null ? NO_PACKAGES : sizeOf(plan, new Set(names)));
  const failed = chosen.filter((p) => p.state === 'failed');
  const good = chosen.filter((p) => p.state === 'done').map((p) => p.name);
  const problem = status.problem;
  const stop =
    problem !== null && problem.code !== 'feed' && problem.code !== 'database' ? <ProblemNote problem={problem} /> : null;

  /**
   * The last question, about `names` and the user's own files: every way to it
   * goes through here. `before`: the files as they were picked. They're looked
   * at once more, and when one isn't what it was, or they don't fit any more,
   * it's back to the review.
   */
  const ask = async (names: readonly string[], before: readonly OwnFile[] | undefined): Promise<void> => {
    if (looking) return;
    if (unseen && before === undefined) {
      change({ back: true });
      return;
    }
    let fresh = own.data;
    if (keep) {
      setLooking(true);
      const read = await own.refetch();
      setLooking(false);
      // the page says so: what was picked can't be checked
      if (read.isError && before !== undefined && before.length > 0) return;
      fresh = read.isError ? undefined : read.data;
    }
    const now = keep ? filePicks(fresh, mine.files) : new Set<string>();
    const coming = pickedFiles(fresh, now);
    const changed = changedPicks(before ?? [], coming);
    if (changed.length > 0 || (fresh !== undefined && filesShortOf(fresh, now, sizeOfAll(names)) !== undefined)) {
      // what it is by now is another choice, for the user to make
      const files = new Map([...mine.files, ...changed.map((f) => [f.path, false] as const)]);
      change({ back: true, changed: changed.map(pathOf), files });
      return;
    }
    setConfirming({
      sha256: image.sha256,
      stage,
      kind: choice.kind,
      keep,
      force,
      brings: [...names],
      behind: plan === null ? null : leftBehind(plan, new Set(names)),
      files: coming,
      filesBehind:
        fresh?.known === true
          ? fresh.files.filter((f) => !now.has(f.path)).map(nameOf)
          : // erasing asks about everything anyway
            keep
            ? null
            : [],
      moreBehind: fresh?.more ?? 0,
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
      {tx('upgrade', 'imageSteps.chooseAnotherImage')}
    </Button>
  );
  const errors = [installError, download.error, cancel.error, discard.error]
    // the router's own word on it says more
    .filter((e) => e !== undefined && e !== null && !(e instanceof RefusedError && e.code === problem?.code))
    .map(errorMessage);
  const alerts = (
    <>
      {stop}
      {own.isRefetchError && keep && (
        <p role="alert" className="text-sm text-destructive">
          {tx('upgrade', 'files.unread')}
        </p>
      )}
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
        title: tx('upgrade', 'imageSteps.downloadingYourPackages'),
        about: tx('upgrade', 'imageSteps.fromTheNewFirmwaresOwnSoftwareSources'),
        body: <Downloading transfer={transfer} kernel={kernel} />,
        foot: (
          <StepFoot safety={tx('upgrade', 'image-steps.safety')}>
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
              {tx('upgrade', 'arrival.stop')}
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
        title: tx('upgrade', 'imageSteps.couldntBeDownloaded', { value: count(failed.length, 'package') }),
        about:
          good.length > 0
            ? tx('upgrade', 'imageSteps.theOthersAreHereTryAgainOr')
            : tx('upgrade', 'imageSteps.tryAgainOrGoOnWithout'),
        body: (
          <div className="flex flex-col gap-4">
            {alerts}
            <Loads transfer={transfer} kernel={kernel} />
          </div>
        ),
        foot: (
          <StepFoot safety={tx('upgrade', 'image-steps.safety.TheRouterIsJustAs')}>
            <Button
              variant="ghost"
              onClick={() => {
                change({ back: true });
              }}
            >
              {tx('upgrade', 'imageSteps.changePackages')}
            </Button>
            <Button
              variant="outline"
              disabled={download.isPending || lookingForFiles}
              onClick={() => {
                if (good.length === 0 || plan === null) {
                  void ask([], mine.reviewed);
                  return;
                }
                change({ edits: exactly(plan, good) });
                get(good);
              }}
            >
              {looking && <Spinner />}
              {good.length > 0
                ? tx('upgrade', 'imageSteps.skipMissing', { count: failed.length })
                : tx('upgrade', 'imageSteps.installWithoutPackages')}
            </Button>
            <Button
              disabled={download.isPending}
              onClick={() => {
                get(chosen.map((p) => p.name));
              }}
            >
              {tx('common', 'tryAgain')}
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
      {tx('upgrade', 'imageSteps.backToReview')}
    </Button>
  );
  if (!mine.back && here && stale) {
    return {
      dialog,
      screen: {
        at: 2,
        title: tx('upgrade', 'imageSteps.yourPackagesNeedDownloadingAgain'),
        body: alerts,
        foot: (
          <StepFoot safety={tx('upgrade', 'image-steps.safety.TheRouterIsJustAs')}>
            {review}
            <Button
              disabled={download.isPending}
              onClick={() => {
                get(good);
              }}
            >
              {download.isPending && <Spinner />}
              {tx('upgrade', 'imageSteps.downloadAgain')}
            </Button>
          </StepFoot>
        ),
      },
    };
  }
  // a fresh page: the files it finds decide whether there's something to look through first
  if (!mine.back && here && transfer !== null && lookingForFiles && mine.reviewed === undefined) {
    return { screen: undefined, dialog: null };
  }
  if (!mine.back && here && transfer !== null && !unseen) {
    return {
      dialog,
      screen: {
        at: 3,
        title: tx('upgrade', 'imageSteps.readyToInstall'),
        about: tx('upgrade', 'imageSteps.yourOnTheRouterCheckedAndWaiting', {
          count: good.length,
        }),
        body: (
          <div className="flex flex-col gap-4">
            {alerts}
            <Loads transfer={transfer} kernel={kernel} />
          </div>
        ),
        foot: (
          <StepFoot safety={tx('upgrade', 'image-steps.safety.NothingHasBeenInstalledYet')}>
            {review}
            <Button
              disabled={lookingForFiles}
              onClick={() => {
                void ask(good, mine.reviewed);
              }}
            >
              {looking && <Spinner />}
              {tx('upgrade', 'install')}
            </Button>
          </StepFoot>
        ),
      },
    };
  }

  const leaves = keep && (plan === null || (carries && plan.packages.some((p) => p.state === 'ready' || p.state === 'unknown')));
  const short = own.data === undefined ? undefined : filesShortOf(own.data, files, sizeOfAll(picks));
  const filesFit = short === undefined;
  // files that weren't there to see yet are looked through once the packages are here
  const leaving: Partial<Draft> = { reviewed: lookingForFiles ? undefined : picked, changed: [] };
  const fits = filesFit && (plan === null || shortOf(plan, sizeOf(plan, picks)) === undefined);
  return {
    dialog,
    screen: {
      at: 1,
      title: tx('upgrade', 'imageSteps.reviewTheUpgrade'),
      body: (
        // what's asked about stays as it is until the question is there
        <div inert={looking} className="flex min-w-0 flex-col gap-5">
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
                label={tx('upgrade', 'force.label')}
                // a warning, so it shows in every theme
                status={tx('upgrade', 'force.warning')}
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
              {tx('upgrade', 'imageSteps.packagesYouAdded')}
            </h3>
            {plan !== null && !carries && plan.packages.length > 0 ? (
              <Behind
                plan={plan}
                why={
                  !keep
                    ? tx('upgrade', 'imageSteps.erasingTheSettingsLeavesYourPackagesBehind')
                    : !image.valid
                      ? tx('upgrade', 'imageSteps.packagesOnlyComeAlongWithAnImage')
                      : tx('upgrade', 'imageSteps.thisFirmwareCantTakePackagesAlongOlder')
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
          {keep && (
            <OwnFiles
              read={own}
              picks={files}
              short={short}
              changed={mine.changed}
              onPick={(path, on) => {
                change({ files: new Map([...mine.files, [path, on] as const]), changed: [] });
              }}
            />
          )}
        </div>
      ),
      foot: (
        <StepFoot safety={tx('upgrade', 'image-steps.safety.NothingHasBeenInstalledYetMore')}>
          {another}
          {picks.size > 0 && (!here || stale) ? (
            <Button
              disabled={!fits || download.isPending}
              onClick={() => {
                change(leaving);
                get([...picks]);
              }}
            >
              {download.isPending && <Spinner />}
              {tx('upgrade', 'imageSteps.downloadPackages', { packages: count(picks.size, 'package') })}
            </Button>
          ) : here && picks.size > 0 ? (
            <Button
              disabled={!filesFit}
              onClick={() => {
                change({ ...leaving, back: false });
              }}
            >
              {tx('upgrade', 'imageSteps.continue')}
            </Button>
          ) : (
            <Button
              // packages could come along, or might: going without them isn't the way the page points
              variant={leaves ? 'outline' : 'default'}
              disabled={(!image.valid && !force) || lookingForFiles || !filesFit}
              onClick={() => {
                void ask([], picked);
              }}
            >
              {looking && <Spinner />}
              {leaves ? tx('upgrade', 'imageSteps.installWithoutPackages') : tx('upgrade', 'install')}
            </Button>
          )}
        </StepFoot>
      ),
    },
  };
}
