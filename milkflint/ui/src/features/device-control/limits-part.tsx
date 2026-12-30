// The apps and time limit part of a group's card: what's blocked now, the
// limit as it stands, and the card's own blocking and allowing of apps for a
// while.
import { Link } from '@tanstack/react-router';
import { BanIcon, CheckIcon } from 'lucide-react';
import { type ReactElement, useId, useState } from 'react';
import { ButtonOrWhy } from '@/components/button-or-why';
import { Button } from '@/components/ui/button';
import { tx } from '@/i18n/core';
import { listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { adguardOf, allowApps, blockApps, type DcStatus, endOverride } from './api';
import { AppPicker, AppsNote } from './app-fields';
import { LimitLine } from './limit-line';
import { atText, type Clock, morningAfter, type Window } from './model';
import { useAppName } from './queries';
import { useChoices } from './use-choices';

export type AppChoices = 'block' | 'allow';

export function LimitsPart({
  target,
  name,
  status,
  windows,
  clock,
  filtering,
  filterOn,
  busy,
  open,
  onOpen,
  onRun,
}: {
  target: string;
  name: string;
  status: DcStatus;
  /** their internet times, for "until tomorrow morning" */
  windows: readonly Window[];
  clock: Clock;
  /** Filtered Milk, which blocks the apps, is answering lookups */
  filtering: boolean;
  /** Filtered Milk is turned on, running or not */
  filterOn: boolean;
  busy: boolean;
  open: AppChoices | undefined;
  onOpen: (c: AppChoices | undefined) => void;
  onRun: (done: string, run: () => Promise<void>) => void;
}): ReactElement {
  const id = useId();
  const appName = useAppName();
  const [picked, setPicked] = useState<string[]>([]);
  const around = useChoices(open, () => {
    onOpen(undefined);
  });
  const blocked = status.blockedApps[target] ?? [];
  const limit = status.limits[target];
  const block = status.blockNow[target];
  const allow = status.allow[target];
  const names = (ids: readonly string[]): string => listText(ids.map(appName));
  const morning = morningAfter(windows, clock);
  const lengths = [
    { label: tx('device-control', 'choice.min30'), until: clock.now + 30 * 60 },
    { label: tx('device-control', 'choice.hour1'), until: clock.now + 60 * 60 },
    { label: tx('device-control', 'choice.until', { time: atText(morning, clock) }), until: morning },
  ];

  const named = (action: string): string => tx('device-control', 'card.actionNamed', { action, name });
  const overridden = (kind: AppChoices, text: string): ReactElement => {
    const end = kind === 'block' ? tx('device-control', 'apps.endBlock') : tx('device-control', 'apps.endAllow');
    return (
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p>{text}</p>
        <Button
          variant="outline"
          size="sm"
          className="h-9"
          disabled={busy}
          aria-label={named(end)}
          onClick={() => {
            onRun(tx('device-control', 'apps.ended', { name }), () => endOverride(target, kind));
          }}
        >
          {end}
        </Button>
      </div>
    );
  };
  // nothing blocks an app while Filtered Milk isn't running
  const why = filtering
    ? undefined
    : tx('device-control', 'apps.needsFilter', {
        why: adguardOf(status) === 'on' ? 'adguard' : filterOn ? 'stopped' : 'off',
      });
  const opener = (kind: AppChoices, icon: ReactElement, label: string): ReactElement => (
    <ButtonOrWhy
      why={why}
      variant="outline"
      size="sm"
      className="h-9"
      disabled={busy}
      aria-label={named(label)}
      aria-expanded={false}
      aria-controls={`${id}-choices`}
      data-opens={kind}
      onClick={() => {
        setPicked([...(block?.apps ?? [])]);
        onOpen(kind);
      }}
    >
      {icon} {label}
    </ButtonOrWhy>
  );
  const choice = (label: string, onClick: () => void, disabled = false): ReactElement => (
    <Button key={label} variant="outline" className="h-10" disabled={busy || disabled} onClick={onClick}>
      {label}
    </Button>
  );
  const blockUntil = (until: number | null) => (): void => {
    onRun(tx('device-control', 'apps.blockedDone', { name }), () => blockApps(target, picked, until));
  };

  return (
    <div ref={around} className="mt-3 grid gap-3 px-5 text-sm">
      {blocked.length > 0 &&
        (filtering ? (
          <p>{tx('device-control', 'apps.blockedNow', { apps: names(blocked) })}</p>
        ) : (
          <p>
            {tx('device-control', 'apps.notBlocked', { apps: names(blocked), adguard: adguardOf(status) })}{' '}
            <Link {...pageLink('dnsfilter')} className="link underline-offset-4">
              {tx('dnsfilter', 'page.filteredMilk')}
            </Link>
          </p>
        ))}
      {block !== undefined &&
        overridden(
          'block',
          tx('device-control', 'apps.blockOverride', {
            apps: names(block.apps),
            open: block.until === 0 ? 'yes' : 'no',
            at: block.until === 0 ? '' : atText(block.until, clock),
          }),
        )}
      {allow !== undefined && overridden('allow', tx('device-control', 'apps.allowOverride', { at: atText(allow.until, clock) }))}
      {limit !== undefined && <LimitLine target={target} name={name} limit={limit} clock={clock} busy={busy} onRun={onRun} />}
      {(open === undefined || !filtering) && (
        <div className="flex flex-wrap gap-2">
          {opener('block', <BanIcon />, tx('device-control', 'apps.blockNow'))}
          {filtering && blocked.length > 0 && opener('allow', <CheckIcon />, tx('device-control', 'apps.allowNow'))}
        </div>
      )}
      {filtering && open !== undefined && (
        <div
          id={`${id}-choices`}
          className="grid gap-2 rounded-lg border p-3"
          role="group"
          aria-label={tx('device-control', `apps.${open}Title`, { name })}
        >
          <p className="font-medium">{tx('device-control', `apps.${open}Title`, { name })}</p>
          {open === 'block' && (
            <>
              <AppPicker label={tx('device-control', 'apps.blocked')} chosen={picked} onChange={setPicked} />
              <AppsNote />
            </>
          )}
          <div className="grid grid-cols-2 gap-2">
            {open === 'block'
              ? [
                  ...lengths.map((l) => choice(l.label, blockUntil(l.until), picked.length === 0)),
                  choice(tx('device-control', 'apps.untilEnded'), blockUntil(null), picked.length === 0),
                ]
              : lengths.map((l) =>
                  choice(l.label, () => {
                    // no apps named: all of them
                    onRun(tx('device-control', 'apps.allowedDone', { name }), () => allowApps(target, [], l.until));
                  }),
                )}
          </div>
          <Button
            variant="ghost"
            className="w-fit justify-self-end"
            onClick={() => {
              onOpen(undefined);
            }}
          >
            {tx('common', 'cancel')}
          </Button>
        </div>
      )}
    </div>
  );
}
