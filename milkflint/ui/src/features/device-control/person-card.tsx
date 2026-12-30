// One person (or a device on its own) on the Device control page: whether
// their internet is on now and until when, their devices (online or when
// last seen), their week, their times in words, their data today, and the
// two things a parent does most: Pause, and Extra time while they're off.
// Pause and Extra time open their choices in place, as large buttons (only
// one of a card's choices is open at a time, its apps' too).
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import {
  ChevronRightIcon,
  ClockPlusIcon,
  PauseIcon,
  PlayIcon,
  ShieldCheckIcon,
  SquarePenIcon,
  TriangleAlertIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { tx, useT } from '@/i18n';
import { formatBytes } from '@/lib/format';
import { cn } from '@/lib/utils';
import type { DcDevice } from './api';
import {
  type Clock,
  deviceRuleText,
  type ExtraChoice,
  localParts,
  nextText,
  type PauseChoice,
  scheduleSummary,
  stateText,
} from './model';
import { WeekTimeline } from './timeline';
import { useChoices } from './use-choices';
import { type Entry, type EntryState, seenText, type Span } from './view';

export type Choices = 'pause' | 'extra';

function badgeOf(st: EntryState): ReactElement {
  if (st.partly) return <Badge variant="warning">{tx('device-control', 'card.badge.partly')}</Badge>;
  switch (st.state.reason) {
    case 'paused':
      return <Badge variant="info">{tx('device-control', 'card.badge.paused')}</Badge>;
    case 'always':
    case 'schedule':
    case 'limit':
    case 'session':
      return <Badge variant="warning">{tx('device-control', 'card.badge.off')}</Badge>;
    case 'extra':
      return <Badge variant="success">{tx('device-control', 'card.badge.extra')}</Badge>;
    case 'free':
      return <Badge variant="success">{tx('device-control', 'card.badge.on')}</Badge>;
  }
}

/** The first letter of a name, for the round mark beside it. */
function initial(name: string): string {
  return Array.from(name.trim())[0]?.toUpperCase() ?? '?';
}

export function PersonCard({
  entry,
  st,
  spans,
  clock,
  devices,
  seen,
  usage,
  me,
  safeSearch,
  filtering,
  extraOk,
  morning,
  busy,
  open,
  onOpen,
  onEdit,
  onPause,
  onExtra,
  onResume,
  children,
}: {
  entry: Entry;
  st: EntryState;
  spans: readonly (readonly Span[])[];
  clock: Clock;
  devices: ReadonlyMap<string, DcDevice>;
  seen: Readonly<Record<string, number>>;
  /** bytes today, received + sent; undefined: not counted */
  usage: number | undefined;
  /** this device's MAC */
  me: string | undefined;
  /** SafeSearch in words, when it's on for them */
  safeSearch: { on: boolean; text: string } | undefined;
  /** their own filtering in words, when they have any */
  filtering: string | undefined;
  /** extra time can be given now (what's off is their Device control times) */
  extraOk: 'yes' | 'old' | 'no';
  /** "until tomorrow morning" in words: "07:00" */
  morning: string;
  busy: boolean;
  open: Choices | undefined;
  onOpen: (c: Choices | undefined) => void;
  onEdit: () => void;
  onPause: (c: PauseChoice) => void;
  onExtra: (c: ExtraChoice) => void;
  onResume: () => void;
  /** their apps and time limit (./limits-part.tsx) */
  children?: ReactNode;
}): ReactElement {
  const t = useT('device-control');
  const tc = useT('common');
  const id = useId();
  const [confirmMe, setConfirmMe] = useState<PauseChoice>();
  const { day, sec } = localParts(clock.now, clock.offset);
  const s = st.state;
  const next = nextText(s, clock);
  const paused = s.reason === 'paused';
  const extra = s.reason === 'extra';
  const mine = me !== undefined && entry.macs.includes(me);
  const windows = entry.own?.windows ?? [];
  const summary = entry.person === undefined ? undefined : scheduleSummary(windows, entry.own?.always === true);

  const close = (): void => {
    onOpen(undefined);
    setConfirmMe(undefined);
  };
  const around = useChoices(open, close);

  const pauseChoices: readonly { value: PauseChoice; label: string }[] = [
    { value: '30m', label: t('choice.min30') },
    { value: '1h', label: t('choice.hour1') },
    { value: 'morning', label: t('choice.until', { time: morning }) },
    { value: 'resume', label: t('choice.untilResume') },
  ];
  const extraChoices: readonly { value: ExtraChoice; label: string }[] = [
    { value: '15m', label: t('choice.min15') },
    { value: '30m', label: t('choice.min30') },
    { value: '1h', label: t('choice.hour1') },
    { value: 'next', label: t('choice.untilNext') },
  ];

  const stateLine = st.partly
    ? t('card.partly', {
        device: devices.get(st.mac ?? '')?.name ?? t('card.oneDevice'),
        state: stateText(s, clock, 'mid'),
      })
    : stateText(s, clock);

  return (
    <Card className="gap-0 py-0" aria-labelledby={`${id}-name`}>
      <div className="flex items-start gap-3 px-5 pt-5">
        <span
          aria-hidden="true"
          className="grid size-10 shrink-0 place-items-center rounded-full bg-muted text-base font-semibold text-foreground"
        >
          {initial(entry.title)}
        </span>
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex min-w-0 items-center justify-between gap-3">
            <h2 id={`${id}-name`} className="truncate text-base font-semibold">
              {entry.title}
            </h2>
            {badgeOf(st)}
          </div>
          <p className="text-xl font-semibold tracking-tight tabular" aria-live="polite">
            {stateLine}
          </p>
          {next !== undefined && !st.partly && <p className="text-sm text-muted-foreground tabular">{next}</p>}
        </div>
      </div>

      <ul className="mt-3 flex flex-wrap gap-x-3 gap-y-1 px-5 text-sm" aria-label={t('card.devices', { name: entry.title })}>
        {entry.macs.map((m) => {
          const d = devices.get(m);
          const on = d?.online === true;
          const last = seen[m];
          return (
            <li key={m} className="flex min-w-0 items-center gap-1.5">
              <span
                aria-hidden="true"
                className={cn('size-2 shrink-0 rounded-full', on ? 'bg-success' : 'border border-muted-foreground')}
              />
              <span className="truncate">{d?.name ?? m}</span>
              <span className="text-xs text-muted-foreground">
                {on ? t('device.online') : last !== undefined ? seenText(last) : t('device.offline')}
                {m === me ? ` · ${t('device.thisDevice')}` : ''}
              </span>
            </li>
          );
        })}
      </ul>

      <div className="mt-4 px-5">
        <WeekTimeline spans={spans} today={day} nowSec={sec} label={t('card.week', { name: entry.title })} />
      </div>

      <div className="mt-3 flex flex-col gap-1 px-5 text-sm">
        {summary !== undefined && <p>{summary}</p>}
        {entry.older.map((r) => (
          <p key={r.section} className="text-muted-foreground">
            {entry.person === undefined ? deviceRuleText(r) : t('card.olderRule', { rule: deviceRuleText(r) })}
          </p>
        ))}
        {(entry.own?.byHand.length ?? 0) > 0 && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {entry.own?.byHand.length === 1
              ? tx('device-control', 'personCard.oneRuleWas')
              : tx('device-control', 'personCard.rulesWere', { value: String(entry.own?.byHand.length) })}{' '}
            {tx('device-control', 'personCard.changedOnTheFirewallPageSoIts')}{' '}
            <Link {...pageLink('firewall')} className="link underline-offset-4">
              {tx('device-control', 'card.byHand.link')}
            </Link>
          </Note>
        )}
        <p className="text-muted-foreground">
          {usage === undefined ? '' : t('card.usage', { bytes: formatBytes(usage) })}
          {usage !== undefined && safeSearch !== undefined ? ' · ' : ''}
          {safeSearch !== undefined && (
            <span className="inline-flex items-center gap-1">
              <ShieldCheckIcon className="size-3.5" aria-hidden="true" />
              {safeSearch.text}
            </span>
          )}
          {filtering !== undefined && (
            <>
              {usage !== undefined || safeSearch !== undefined ? ' · ' : ''}
              {filtering}
            </>
          )}
        </p>
      </div>

      {children}

      <div ref={around} className="mt-4 border-t px-5 py-4">
        {open === undefined ? (
          <div className="flex flex-wrap items-center gap-2">
            {paused || extra ? (
              <Button size="lg" className="h-11 min-w-32 flex-1 sm:flex-none" disabled={busy} onClick={onResume}>
                <PlayIcon /> {paused ? t('card.resume') : t('card.endExtra')}
              </Button>
            ) : (
              <Button
                size="lg"
                className="h-11 min-w-32 flex-1 sm:flex-none"
                disabled={busy || entry.macs.length === 0}
                aria-expanded={false}
                aria-controls={`${id}-choices`}
                data-opens="pause"
                onClick={() => {
                  onOpen('pause');
                }}
              >
                <PauseIcon /> {t('card.pause')}
              </Button>
            )}
            {extraOk !== 'no' && st.blocked && !paused && (
              <Button
                size="lg"
                variant="outline"
                className="h-11 min-w-32 flex-1 sm:flex-none"
                disabled={busy}
                aria-expanded={false}
                aria-controls={`${id}-choices`}
                data-opens="extra"
                onClick={() => {
                  onOpen('extra');
                }}
              >
                <ClockPlusIcon /> {t('card.extra')}
              </Button>
            )}
            <Button
              size="lg"
              variant="ghost"
              className="ml-auto h-11"
              onClick={onEdit}
              aria-label={t('card.editNamed', { name: entry.title })}
            >
              <SquarePenIcon /> {t('card.edit')}
            </Button>
          </div>
        ) : (
          <div id={`${id}-choices`} role="group" aria-labelledby={`${id}-choices-title`} className="flex flex-col gap-3">
            <p id={`${id}-choices-title`} className="text-sm font-medium">
              {open === 'pause' ? t('card.choices.pause', { name: entry.title }) : t('card.choices.extra', { name: entry.title })}
            </p>
            {open === 'extra' && extraOk === 'old' ? (
              <p className="text-sm text-muted-foreground">{t('card.extraOld')}</p>
            ) : confirmMe !== undefined ? (
              <Note tone="warning" icon={<TriangleAlertIcon />} title={t('card.confirmMe.title')}>
                {t('card.confirmMe.body')}
              </Note>
            ) : null}
            <div className="grid grid-cols-2 gap-2">
              {open === 'pause'
                ? pauseChoices.map((c) => (
                    <Button
                      key={c.value}
                      size="lg"
                      className="h-11"
                      variant={confirmMe === c.value ? 'destructive' : 'outline'}
                      disabled={busy}
                      onClick={() => {
                        if (mine && confirmMe !== c.value) {
                          setConfirmMe(c.value);
                          return;
                        }
                        setConfirmMe(undefined);
                        onPause(c.value);
                      }}
                    >
                      {confirmMe === c.value ? t('card.pauseAnyway') : c.label}
                    </Button>
                  ))
                : extraOk === 'yes'
                  ? extraChoices.map((c) => (
                      <Button
                        key={c.value}
                        size="lg"
                        className="h-11"
                        variant="outline"
                        disabled={busy}
                        onClick={() => {
                          onExtra(c.value);
                        }}
                      >
                        {c.label}
                      </Button>
                    ))
                  : null}
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2">
              {open === 'extra' && extraOk === 'old' ? (
                <Button variant="outline" onClick={onEdit}>
                  {t('card.editNamed', { name: entry.title })} <ChevronRightIcon />
                </Button>
              ) : (
                <span className="text-xs text-muted-foreground">
                  {open === 'pause' ? t('card.pauseNote') : t('card.extraNote')}
                </span>
              )}
              <Button variant="ghost" onClick={close}>
                {tc('cancel')}
              </Button>
            </div>
          </div>
        )}
      </div>
    </Card>
  );
}
