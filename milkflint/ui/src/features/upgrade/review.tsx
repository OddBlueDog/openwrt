import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Step 2: what would happen. What the router made of the image, whether the
// settings stay, and each package the user added: brought along, already in
// the new firmware, a choice to make, or not to be had and why.
import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { CheckCircle2Icon, InfoIcon, LoaderCircleIcon, RefreshCwIcon, TriangleAlertIcon, XCircleIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, type Ref, useEffect, useRef, useState } from 'react';
import { CopyButton } from '@/components/copy-button';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Progress } from '@/components/ui/progress';
import { Switch } from '@/components/ui/switch';
import { formatBytes, listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn, errorMessage } from '@/lib/utils';
import { useForgetPackages, useRememberPackages } from '../packages/queries';
import { erasedText, type KeepChoice } from './keep';
import {
  askText,
  type Change,
  count,
  groupsOf,
  type Image,
  leftBehind,
  type Plan,
  type PlanPackage,
  type Problem,
  reasonText,
  shortOf,
  sizeOf,
  sumUp,
} from './model';
import { Fold, ProblemNote, Said } from './parts';
import { upgradeQueries, useCheckAgain } from './queries';

function ChangeRows({ title, rows }: { title: string; rows: Change[] }): ReactElement | null {
  if (rows.length === 0) return null;
  return (
    <div className="flex flex-col gap-1">
      <p className="font-medium text-foreground">
        {title} <span className="font-normal text-muted-foreground tabular">({rows.length})</span>
      </p>
      <ul className="flex flex-col gap-1">
        {rows.map((c) => (
          <li key={c.name} className="flex flex-wrap items-baseline justify-between gap-x-4">
            <span className="min-w-0 break-all">{c.name}</span>
            <span className="font-mono text-xs break-all">
              {c.now !== null && c.next !== null ? `${c.now} → ${c.next}` : (c.now ?? c.next)}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** What the firmware's own packages change, read when it's opened. */
function OwnChanges({ sha256 }: { sha256: string }): ReactElement {
  const changes = useQuery(upgradeQueries.changes(sha256));
  if (changes.data === undefined)
    return <p>{changes.isError ? errorMessage(changes.error) : tx('upgrade', 'review.comparing')}</p>;
  const { updated, added, removed, drivers } = sumUp(changes.data);
  if (changes.data.length === 0) return <p>{tx('upgrade', 'review.nothingEveryPackageInItHasThe')}</p>;
  return (
    <div className="flex max-h-72 flex-col gap-3 overflow-y-auto border-y py-3 pr-2">
      <ChangeRows title={tx('upgrade', 'review.updated')} rows={updated} />
      <ChangeRows title={tx('upgrade', 'review.new')} rows={added} />
      <ChangeRows title={tx('upgrade', 'review.gone')} rows={removed} />
      {drivers > 0 && (
        <p>
          <T ns="upgrade" k="review.moveWithTheKernel" values={{ value: count(drivers, 'driver') }} />
        </p>
      )}
    </div>
  );
}

function Detail({ label, children }: { label: string; children: ReactNode }): ReactElement {
  return (
    <div className="grid gap-x-4 sm:grid-cols-[6rem_minmax(0,1fr)]">
      <dt>{label}</dt>
      <dd className="min-w-0 break-all text-foreground">{children}</dd>
    </div>
  );
}

/** What the router's checks said about the file, and what they don't say. */
export function ImageReport({ image }: { image: Image }): ReactElement {
  const [compare, setCompare] = useState(false);
  return (
    <div className="flex flex-col gap-3">
      {image.valid ? (
        <Note tone="success" icon={<CheckCircle2Icon />} title={tx('upgrade', 'valid.title')}>
          {image.published
            ? tx('upgrade', 'review.itsMilkFlintsOwnReleaseItsSignatureAnd')
            : tx('upgrade', 'review.itWasMadeForThisModelWhere')}
        </Note>
      ) : (
        <div role="alert" className="flex flex-col gap-2">
          <Note tone="destructive" icon={<XCircleIcon />} title={tx('upgrade', 'invalid.title')}>
            {image.failed.length > 0
              ? tx('upgrade', 'review.failedChecks', { value: image.failed.join(', ') })
              : tx('upgrade', 'review.itFailedTheRoutersChecks')}
          </Note>
          <Said>{image.output}</Said>
        </div>
      )}
      {image.direction === 'older' && (
        <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'review.thisGoesBackToAnOlderVersion')}>
          {tx('upgrade', 'review.settingsMadeByTheNewerVersionMay')}
        </Note>
      )}
      <div className="flex flex-wrap items-start gap-x-6 gap-y-2">
        <Fold label={tx('upgrade', 'review.fileDetails')}>
          <dl className="flex flex-col gap-1.5">
            <Detail label={tx('upgrade', 'detail.file')}>{image.name === '' ? '—' : image.name}</Detail>
            <Detail label={tx('upgrade', 'detail.size')}>{formatBytes(image.size)}</Detail>
            <Detail label={tx('upgrade', 'detail.sha')}>
              <span className="font-mono text-xs">{image.sha256}</span>{' '}
              <CopyButton value={image.sha256} label={tx('upgrade', 'review.theSHA256')} className="align-middle" />
            </Detail>
          </dl>
        </Fold>
        {image.firmware !== null && (
          <Fold
            label={tx('upgrade', 'review.changesInItsOwnPackages')}
            onOpen={() => {
              setCompare(true);
            }}
          >
            {compare && <OwnChanges sha256={image.sha256} />}
          </Fold>
        )}
      </div>
    </div>
  );
}

/** Keep the settings or erase them, as clearly as it can be said. */
export function Settings({
  choice,
  keep,
  onKeep,
}: {
  choice: KeepChoice;
  keep: boolean;
  onKeep: (keep: boolean) => void;
}): ReactElement {
  return (
    <div className="flex flex-col">
      <Field
        id="up-keep"
        label={tx('upgrade', 'keep.label')}
        // why it can't be kept is the switch's state, so it shows in every theme
        hint={choice.allowed ? choice.reason : undefined}
        status={choice.allowed ? undefined : choice.reason}
        why={
          <div className="flex flex-col gap-1.5">
            <p>
              <T ns="upgrade" k="review.keptTheRouterComesBackWithThe" values={{ value: erasedText(choice.kind) }} />
            </p>
            <p>{tx('upgrade', 'keep.why.others')}</p>
            <p className="text-muted-foreground">
              {tx('upgrade', 'review.erasingIs')} <code className="font-mono text-foreground">{ERASE_COMMAND}</code>.
            </p>
          </div>
        }
      >
        <div className="flex items-center gap-3">
          <Switch id="up-keep" checked={keep} disabled={!choice.allowed} onCheckedChange={onKeep} />
          <span className="text-sm">{keep ? tx('upgrade', 'keep.kept') : tx('upgrade', 'keep.erased')}</span>
        </div>
      </Field>
      {!keep && (
        <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'erasing.title')} className="pb-3.5">
          {erasedText(choice.kind)}
        </Note>
      )}
    </div>
  );
}

function Version({ now, next }: { now: string | null; next: string | null }): ReactElement {
  return (
    <span className="font-mono text-xs break-all text-muted-foreground">
      {next === now || now === null || next === null ? (next ?? now) : `${now} → ${next}`}
      {next === now && <span className="font-sans"> {tx('upgrade', 'review.sameVersion')}</span>}
    </span>
  );
}

const ERASE_COMMAND = 'sysupgrade -n';
const missedText = (): string => tx('upgrade', 'review.notInstalledNowAnEarlierUpgradeCouldnt');

/** A package that can come along, with its box. */
function Pick({
  item,
  size,
  picked,
  onPick,
}: {
  item: PlanPackage;
  size: number;
  picked: boolean;
  onPick: (on: boolean) => void;
}): ReactElement {
  const notes = [
    ...(item.now === null ? [missedText()] : []),
    ...(item.ask === null ? [] : [askText(item.ask)]),
    ...(item.service_off ? [tx('upgrade', 'review.itsServiceIsTurnedOffAndStays')] : []),
  ];
  return (
    <li>
      <label className="flex cursor-pointer items-start gap-3 py-2.5 text-sm">
        <input
          type="checkbox"
          className="mt-0.5 size-4 shrink-0 accent-primary"
          checked={picked}
          onChange={(e) => {
            onPick(e.target.checked);
          }}
        />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex flex-wrap items-baseline justify-between gap-x-4">
            <span className="font-medium break-all">{item.name}</span>
            <span className="text-muted-foreground tabular">{formatBytes(size)}</span>
          </span>
          <Version now={item.now} next={item.next} />
          {notes.map((n) => (
            <span key={n} className="text-muted-foreground">
              {n}
            </span>
          ))}
        </span>
      </label>
    </li>
  );
}

/** Rows a group shows without scrolling. */
const LONG = 8;

function Group({
  title,
  about,
  action,
  heading,
  children,
}: {
  title: string;
  about?: ReactNode;
  action?: ReactNode;
  /** for the keyboard, when the row it was on is gone */
  heading?: Ref<HTMLHeadingElement>;
  children: ReactElement[];
}): ReactElement {
  // a long list scrolls in its own box, so the button that goes on stays near
  const long = children.length > LONG;
  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <h4 ref={heading} tabIndex={heading === undefined ? undefined : -1} className="text-sm font-medium outline-none">
          {title}
          {long && <span className="font-normal text-muted-foreground tabular"> ({children.length})</span>}
        </h4>
        {action}
      </div>
      {about !== undefined && <p className="text-sm text-muted-foreground">{about}</p>}
      <ul className={cn('divide-y', long && 'max-h-96 overflow-y-auto border-y pr-2')}>{children}</ul>
    </div>
  );
}

/** Names to take away: what stays behind, to add again later. */
export function Names({ names }: { names: readonly string[] }): ReactElement {
  return (
    <p className="max-h-32 overflow-y-auto break-words text-foreground">
      {names.join(', ')} <CopyButton value={names.join(' ')} label={tx('upgrade', 'review.theNames')} className="align-middle" />
    </p>
  );
}

const ownInternetText = (): string => tx('upgrade', 'review.ifYourInternetConnectionNeedsOneOf');

/** Nothing can come along, for `why`. */
export function Behind({ why, plan }: { why: ReactNode; plan: Plan }): ReactElement {
  const gone = leftBehind(plan, new Set());
  if (gone.length === 0)
    return <p className="text-sm text-muted-foreground">{tx('upgrade', 'review.theNewFirmwareAlreadyHasEverythingYou')}</p>;
  return (
    <Note
      tone="warning"
      icon={<TriangleAlertIcon />}
      title={tx('upgrade', 'review.youAddedWillBeGone', { value: count(gone.length, 'package') })}
    >
      <div className="flex flex-col gap-1.5">
        <p>
          <T ns="upgrade" k="review.youCanAddThemAgainAfterwards" values={{ why, OWN_INTERNET: ownInternetText() }} />
        </p>
        <Names names={gone} />
      </div>
    </Note>
  );
}

/** A package that can't come along, and whether later upgrades should look for it. */
function OutRow({ item, kernel }: { item: PlanPackage; kernel: string | null | undefined }): ReactElement {
  const forget = useForgetPackages();
  const remember = useRememberPackages();
  const { name, dropped } = item;
  const [now, other] = dropped ? [remember, forget] : [forget, remember];
  // one left behind earlier goes from the list at once; one that's here, not before the upgrade
  const words = dropped
    ? tx('upgrade', 'review.tryAgainAfterAll')
    : item.now === null
      ? tx('upgrade', 'review.forget')
      : tx('upgrade', 'review.dontTryAgain');
  return (
    <li className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1.5 py-2.5 text-sm">
      <span className="flex min-w-0 flex-1 basis-56 items-start gap-3">
        <XCircleIcon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="font-medium break-all">{name}</span>
          <span className="text-muted-foreground">{reasonText(item.reason, kernel)}</span>
          {item.now === null && <span className="text-muted-foreground">{missedText()}</span>}
          {dropped && <span>{tx('upgrade', 'review.thisUpgradeRemovesItAndLaterOnes')}</span>}
          {now.isError && (
            <span role="alert" className="text-destructive">
              {errorMessage(now.error)}
            </span>
          )}
        </span>
      </span>
      <Button
        variant="outline"
        size="sm"
        className="max-sm:ml-7"
        aria-label={`${words}: ${name}`}
        // not `disabled`: that would take the keyboard off it
        aria-disabled={now.isPending}
        onClick={() => {
          if (now.isPending) return;
          other.reset();
          now.mutate([name]);
        }}
      >
        {words}
      </Button>
    </li>
  );
}

/** What can't come along, and what becomes of it. */
function Out({ items, kernel }: { items: PlanPackage[]; kernel: string | null | undefined }): ReactElement {
  const heading = useRef<HTMLHeadingElement>(null);
  const rows = items.length;
  const before = useRef(rows);
  useEffect(() => {
    const fewer = rows < before.current;
    before.current = rows;
    // the button that was pressed went with its row
    if (fewer && document.activeElement === document.body) heading.current?.focus({ preventScroll: true });
  }, [rows]);
  return (
    <Group
      title={tx('upgrade', 'review.cantComeAlong')}
      heading={heading}
      about={
        <>
          {tx('upgrade', 'review.theNewFirmwareWontHaveThese')}{' '}
          <Link {...pageLink('packages')} className="font-medium link">
            {tx('upgrade', 'result.systemPackages')}
          </Link>{' '}
          {tx('upgrade', 'review.keepsThemOnAListAndThe')} {ownInternetText()}
        </>
      }
    >
      {items.map((p) => (
        <OutRow key={p.name} item={p} kernel={kernel} />
      ))}
    </Group>
  );
}

/** How much the picks take of what there is. */
function Room({
  plan,
  picks,
  offered,
}: {
  plan: Plan;
  picks: ReadonlySet<string>;
  offered: readonly PlanPackage[];
}): ReactElement {
  const size = sizeOf(plan, picks);
  const short = shortOf(plan, size);
  const used = short === 'memory' ? size.download : size.storage;
  const all = shortOf(plan, sizeOf(plan, new Set(offered.map((p) => p.name)))) === undefined;
  const room = short === 'memory' ? plan.room.memory : plan.room.storage;
  return (
    <div role="status" className="flex flex-col gap-1.5 text-sm">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-0.5 tabular">
        <span className="font-medium">
          {picks.size === 0
            ? tx('upgrade', 'review.nothingPicked')
            : tx('upgrade', 'review.pickedToDownload', {
                value: count(picks.size, 'package'),
                value2: formatBytes(size.download),
              })}
        </span>
        <span className={cn('text-muted-foreground', short !== undefined && 'font-medium text-destructive')}>
          <T
            ns="upgrade"
            k="review.of"
            values={{
              value: formatBytes(used),
              value2: formatBytes(room),
              value3: short === 'memory' ? tx('upgrade', 'review.memory') : tx('upgrade', 'review.storage'),
            }}
          />
        </span>
      </div>
      <Progress
        value={room === 0 ? 100 : (used / room) * 100}
        aria-label={tx('upgrade', 'review.roomThePickedPackagesTake')}
        className="h-1.5"
        indicatorClassName={short === undefined ? undefined : 'bg-destructive'}
      />
      {short === undefined && !all && (
        <p className="text-muted-foreground">{tx('upgrade', 'review.thereIsntRoomForAllOfThem')}</p>
      )}
      {short !== undefined && (
        <p className="text-destructive">
          {short === 'memory'
            ? tx('upgrade', 'review.moreThanTheRoutersMemoryCanHold')
            : tx('upgrade', 'review.moreThanTheNewFirmwareHasStorage')}
        </p>
      )}
    </div>
  );
}

/** Why the list isn't whole, who it's about, and another look. */
function LookAgain({
  problem,
  unread,
  unknown,
}: {
  problem: Problem | null;
  /** software sources, by address; none: the router no longer says which */
  unread: readonly string[];
  /** the packages nobody can tell about, by name */
  unknown: readonly string[];
}): ReactElement {
  const again = useCheckAgain();
  return (
    <div className="flex flex-col items-start gap-3">
      {problem === null ? (
        <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'review.someSoftwareSourcesCouldntBeRead')}>
          {unread.length > 0 && (
            <>
              <span className="break-all">{listText(unread)}</span>.{' '}
            </>
          )}
          {tx('upgrade', 'review.packagesFromThereMayShowAsUnavailable')}
        </Note>
      ) : (
        <ProblemNote problem={problem} />
      )}
      {unknown.length > 0 && (
        <div className="flex flex-col gap-0.5 text-sm">
          <p className="text-muted-foreground">{tx('upgrade', 'review.ifYouInstallNowTheseStayBehind')}</p>
          <Names names={unknown} />
        </div>
      )}
      <Button
        variant="outline"
        size="sm"
        disabled={again.isPending}
        onClick={() => {
          again.mutate();
        }}
      >
        <T
          ns="upgrade"
          k="review.checkAgain"
          values={{ value: again.isPending ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon /> }}
        />
      </Button>
      {again.isError && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(again.error)}
        </p>
      )}
    </div>
  );
}

/** The packages the user added, and what becomes of each. `problem`: why they couldn't be looked up. */
export function Packages({
  plan,
  problem,
  kernel,
  picks,
  onPick,
}: {
  plan: Plan | null;
  problem: Problem | null;
  /** the new firmware's */
  kernel: string | null | undefined;
  picks: ReadonlySet<string>;
  onPick: (names: readonly string[], on: boolean) => void;
}): ReactElement | null {
  if (plan === null) return problem === null ? null : <LookAgain problem={problem} unread={[]} unknown={[]} />;
  const { offered, ask, out, unknown, included } = groupsOf(plan);
  const every = offered.length > 0 && offered.every((p) => picks.has(p.name));
  const row = (p: PlanPackage): ReactElement => (
    <Pick
      key={p.name}
      item={p}
      size={sizeOf(plan, new Set([p.name])).download}
      picked={picks.has(p.name)}
      onPick={(on) => {
        onPick([p.name], on);
      }}
    />
  );
  return (
    <div className="flex flex-col gap-5">
      {(problem !== null || plan.unread.length > 0 || unknown.length > 0) && (
        <LookAgain problem={problem} unread={plan.unread} unknown={unknown.map((p) => p.name)} />
      )}
      {offered.length > 0 && (
        <Group
          title={tx('upgrade', 'review.canComeAlong')}
          about={tx('upgrade', 'review.about')}
          action={
            offered.length > 1 && (
              <Button
                variant="link"
                size="sm"
                className="h-6 px-0"
                onClick={() => {
                  onPick(
                    offered.map((p) => p.name),
                    !every,
                  );
                }}
              >
                {every ? tx('upgrade', 'review.pickNone') : tx('upgrade', 'review.pickAll')}
              </Button>
            )
          }
        >
          {offered.map(row)}
        </Group>
      )}
      {ask.length > 0 && (
        <Group title={tx('upgrade', 'review.yourChoice')} about={tx('upgrade', 'review.about.ThereSSomethingToKnow')}>
          {ask.map(row)}
        </Group>
      )}
      {out.length > 0 && <Out items={out} kernel={kernel} />}
      {included.length > 0 && (
        <Note tone="success" icon={<CheckCircle2Icon />}>
          <T ns="upgrade" k="review.theNewFirmwareAlreadyHas" values={{ value: listText(included.map((p) => p.name)) }} />
        </Note>
      )}
      {offered.length + ask.length > 0 && <Room plan={plan} picks={picks} offered={offered} />}
      {plan.packages.length === 0 && (
        <Note tone="info" icon={<InfoIcon />}>
          {tx('upgrade', 'review.youHaventAddedAnyPackagesSoTheres')}
        </Note>
      )}
    </div>
  );
}
