import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Device control on Home: each person's state now (off until 07:00, paused
// until 19:30, on) with Pause, or Resume, beside it. Pause offers its four
// lengths in place. It reads the people and their rules once and the
// router's pause and clock every 15 s, while it's on Home; two of them share
// the calls.
import { dashboardQueries } from './queries';
import { useLive } from '@/lib/query/use-live';
import { useRead } from '@/lib/query/use-read';
import { PauseIcon, PlayIcon, XIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { pageLink } from '@/lib/router';
import { cn, errorMessage } from '@/lib/utils';
import { clockOf, overridesOf, pause, resume } from '../device-control/api';
import { atText, morningAfter, type PauseChoice, pauseUntil, stateText } from '../device-control/model';
import { LimitLine } from '../device-control/limit-line';
import { useDeviceAction } from '../device-control/queries';
import { entryState } from '../device-control/view';
import { EMPTY_GOES } from './fit';
import { Dot, OffNote, Widget, WidgetLink } from './widget';

const CHOICES: readonly { value: PauseChoice; label: string }[] = [
  {
    value: '30m',
    get label(): string {
      return tx('dashboard', 'deviceControl.choice.halfHour');
    },
  },
  {
    value: '1h',
    get label(): string {
      return tx('dashboard', 'deviceControl.choice.hour');
    },
  },
  {
    value: 'morning',
    get label(): string {
      return tx('dashboard', 'deviceControl.choice.morning');
    },
  },
  {
    value: 'resume',
    get label(): string {
      return tx('dashboard', 'deviceControl.choice.resume');
    },
  },
];

export function DeviceControlCard(): ReactElement {
  const people = useRead(dashboardQueries.deviceControl());
  const status = useLive(dashboardQueries.deviceControlStatus());
  const [choosing, setChoosing] = useState<string>();
  const act = useDeviceAction();
  const busy = act.isPending;
  const run = (action: () => Promise<void>): void => {
    act.mutate(action, {
      onSuccess: () => {
        setChoosing(undefined);
      },
    });
  };
  const link = <WidgetLink to={pageLink('device-control')}>{tx('dashboard', 'widget.device-control.title')}</WidgetLink>;

  if (people.data === undefined || status.data === undefined) {
    return (
      <Widget aside={link}>
        <OffNote action={null}>
          {people.error !== undefined || status.error !== undefined
            ? tx('dashboard', 'deviceControl.error')
            : tx('dashboard', 'deviceControl.loading')}
        </OffNote>
      </Widget>
    );
  }
  const { list, rules } = people.data;
  if (list.length === 0) {
    return (
      <Widget>
        <OffNote action={<WidgetLink to={pageLink('device-control')}>{tx('dashboard', 'deviceControl.setTimes')}</WidgetLink>}>
          {tx('dashboard', 'deviceControl.intro')}
        </OffNote>
      </Widget>
    );
  }
  const clock = clockOf(status.data);
  const o = overridesOf(status.data);
  const { limits } = status.data;
  const rows = list.map((e) => ({ e, st: entryState(e, rules, o, clock, limits[e.key]) }));
  const off = rows.filter((r) => r.st.blocked).length;
  const picked = rows.find((r) => r.e.key === choosing);

  return (
    <Widget
      status={off === 0 ? tx('dashboard', 'deviceControl.allOn') : tx('dashboard', 'deviceControl.offNow', { count: off })}
      aside={link}
    >
      {picked !== undefined ? (
        <div
          className="flex flex-col gap-2 px-5"
          role="group"
          aria-label={tx('dashboard', 'deviceControlCard.pause', { title: picked.e.title })}
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm font-medium">
              <T ns="dashboard" k="deviceControlCard.pause" values={{ title: picked.e.title }} />
            </span>
            <Button
              variant="ghost"
              size="icon"
              aria-label={tx('common', 'cancel')}
              onClick={() => {
                setChoosing(undefined);
              }}
            >
              <XIcon />
            </Button>
          </div>
          <div className="grid grid-cols-2 gap-2">
            {CHOICES.map((c) => {
              const until = pauseUntil(c.value, picked.e.own?.windows ?? [], clock);
              return (
                <Button
                  key={c.value}
                  variant="outline"
                  className="h-10"
                  disabled={busy}
                  onClick={() => {
                    run(() => pause(picked.e.macs, until));
                  }}
                >
                  {c.value === 'morning'
                    ? tx('dashboard', 'deviceControlCard.until', {
                        value: atText(morningAfter(picked.e.own?.windows ?? [], clock), clock),
                      })
                    : c.label}
                </Button>
              );
            })}
          </div>
        </div>
      ) : (
        <ul className={cn('mt-auto flex flex-col divide-y px-5', EMPTY_GOES)} aria-label={tx('dashboard', 'deviceControl.list')}>
          {rows.map(({ e, st }) => {
            const paused = st.state.reason === 'paused';
            const limit = limits[e.key];
            return (
              <li key={e.key} data-fit className="flex flex-wrap items-center justify-between gap-3 py-2 first:pt-0 last:pb-0">
                <span className="flex min-w-0 items-center gap-2">
                  <Dot tone={st.blocked ? (paused ? 'info' : 'warning') : 'success'} />
                  <span className="flex min-w-0 flex-col">
                    <span className="truncate text-sm font-medium">{e.title}</span>
                    <span className="truncate text-xs text-muted-foreground tabular">{stateText(st.state, clock)}</span>
                  </span>
                </span>
                {paused ? (
                  <Button
                    variant="outline"
                    size="sm"
                    className="h-9 shrink-0"
                    disabled={busy}
                    aria-label={tx('dashboard', 'deviceControlCard.resume', { title: e.title })}
                    onClick={() => {
                      run(() => resume(e.macs));
                    }}
                  >
                    <PlayIcon /> {tx('dashboard', 'deviceControl.resume')}
                  </Button>
                ) : (
                  <Button
                    variant="outline"
                    size="sm"
                    className="h-9 shrink-0"
                    disabled={busy}
                    aria-label={tx('dashboard', 'deviceControlCard.pause', { title: e.title })}
                    onClick={() => {
                      setChoosing(e.key);
                    }}
                  >
                    <PauseIcon /> {tx('dashboard', 'deviceControl.pause')}
                  </Button>
                )}
                {limit !== undefined && (
                  <div className="basis-full">
                    <LimitLine
                      target={e.key}
                      name={e.title}
                      limit={limit}
                      clock={clock}
                      busy={busy}
                      onRun={(_, action) => {
                        run(action);
                      }}
                    />
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {act.error !== null && (
        <p role="alert" className="px-5 text-xs text-destructive">
          {errorMessage(act.error)}
        </p>
      )}
    </Widget>
  );
}
