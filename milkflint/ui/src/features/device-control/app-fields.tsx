// The fields for app blocks and time limits, in the group and device sheet
// and (app blocks alone) a network's on the Filtered Milk page.
import { useQuery } from '@tanstack/react-query';
import { InfoIcon, PlusIcon, TriangleAlertIcon, XIcon } from 'lucide-react';
import { type ReactElement, useId } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Segmented } from '@/components/ui/segmented';
import { tx } from '@/i18n/core';
import { cn, errorMessage } from '@/lib/utils';
import { ScheduleFields, SwitchRow } from '../firewall/parts';
import {
  type AppBlock,
  BEDTIME,
  blockError,
  cautions,
  type LimitForm,
  limitError,
  minutesError,
  type Times,
} from './limits-model';
import type { Day } from './model';
import { deviceControlQueries } from './queries';

const CATEGORIES = ['social', 'messaging', 'video', 'music', 'games', 'other'] as const;

/**
 * That blocking an app isn't exact: it's by the names a device looks up, and
 * a device keeps the answers it has. Wherever apps are picked to block.
 */
export function AppsNote(): ReactElement {
  return (
    <Note tone="info" icon={<InfoIcon />} title={tx('device-control', 'apps.inexact.title')}>
      {tx('device-control', 'apps.inexact.body')}
    </Note>
  );
}

/** The router's apps as toggles, by kind, with what blocking each may also do. */
export function AppPicker({
  label,
  chosen,
  onChange,
}: {
  label: string;
  chosen: readonly string[];
  onChange: (ids: string[]) => void;
}): ReactElement {
  const { data: apps = [], error, refetch } = useQuery(deviceControlQueries.apps());
  return (
    <div className="grid gap-2" role="group" aria-label={label}>
      {error !== null && apps.length === 0 && (
        <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('device-control', 'apps.notRead')}>
          <p>{errorMessage(error)}</p>
          <Button
            variant="outline"
            size="sm"
            className="mt-1"
            onClick={() => {
              void refetch();
            }}
          >
            {tx('common', 'tryAgain')}
          </Button>
        </Note>
      )}
      {CATEGORIES.map((category) => {
        const theirs = apps.filter((a) => a.category === category);
        if (theirs.length === 0) return null;
        return (
          <div key={category} className="grid gap-1">
            <span className="text-xs text-muted-foreground">{tx('device-control', `apps.category.${category}`)}</span>
            <div className="flex flex-wrap gap-1.5">
              {theirs.map((a) => {
                const on = chosen.includes(a.id);
                return (
                  <label
                    key={a.id}
                    className={cn(
                      'flex min-h-9 cursor-pointer items-center gap-2 rounded-md border px-3 text-sm has-focus-visible:ring-2 has-focus-visible:ring-ring',
                      on && 'border-primary bg-primary-subtle font-medium',
                    )}
                  >
                    <input
                      type="checkbox"
                      className="size-4 accent-primary"
                      checked={on}
                      onChange={() => {
                        onChange(on ? chosen.filter((id) => id !== a.id) : [...chosen, a.id]);
                      }}
                    />
                    {a.name}
                  </label>
                );
              })}
            </div>
          </div>
        );
      })}
      {cautions(chosen).map((text) => (
        <p key={text} className="text-xs text-muted-foreground">
          {text}
        </p>
      ))}
    </div>
  );
}

function TimesFields({ id, value, onChange }: { id: string; value: Times; onChange: (t: Times) => void }): ReactElement {
  return (
    <ScheduleFields
      id={id}
      nights
      value={value}
      onChange={(s) => {
        onChange({ start: s.start, stop: s.stop, days: s.days as Day[] });
      }}
    />
  );
}

/** Sets of apps, each blocked always or at set times. */
export function BlocksEditor({
  blocks,
  onChange,
}: {
  blocks: readonly AppBlock[];
  onChange: (blocks: AppBlock[]) => void;
}): ReactElement {
  const id = useId();
  const set = (i: number, block: AppBlock): void => {
    onChange(blocks.map((b, at) => (at === i ? block : b)));
  };
  return (
    <div className="grid gap-3">
      {blocks.map((b, i) => (
        <div key={i} className="grid gap-3 rounded-lg border p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <Segmented<'always' | 'times'>
              label={tx('device-control', 'apps.when')}
              value={b.times === undefined ? 'always' : 'times'}
              onChange={(when) => {
                set(i, { ...b, times: when === 'always' ? undefined : { ...BEDTIME, days: [...BEDTIME.days] } });
              }}
              options={[
                { value: 'always', label: tx('device-control', 'sheet.when.always') },
                { value: 'times', label: tx('device-control', 'sheet.when.times') },
              ]}
            />
            <Button
              variant="ghost"
              size="icon"
              aria-label={tx('device-control', 'apps.remove', { n: i + 1 })}
              onClick={() => {
                onChange(blocks.filter((_, at) => at !== i));
              }}
            >
              <XIcon />
            </Button>
          </div>
          {b.times !== undefined && (
            <TimesFields
              id={`${id}-${String(i)}`}
              value={b.times}
              onChange={(times) => {
                set(i, { ...b, times });
              }}
            />
          )}
          <AppPicker
            label={tx('device-control', 'apps.blocked')}
            chosen={b.apps}
            onChange={(chosen) => {
              set(i, { ...b, apps: chosen });
            }}
          />
          {blockError(b) !== undefined && <p className="text-xs text-muted-foreground">{blockError(b)}</p>}
        </div>
      ))}
      <Button
        variant="outline"
        size="sm"
        className="h-9 w-fit"
        onClick={() => {
          onChange([...blocks, { apps: [], times: undefined }]);
        }}
      >
        <PlusIcon /> {tx('device-control', 'apps.add')}
      </Button>
      {blocks.length > 0 && <AppsNote />}
    </div>
  );
}

export function LimitFields({ value, onChange }: { value: LimitForm; onChange: (l: LimitForm) => void }): ReactElement {
  const id = useId();
  const error = limitError(value);
  const neither = value.weekday === '' && value.weekend === '';
  const minutes = (key: 'weekday' | 'weekend'): ReactElement => (
    <div className="grid gap-1.5">
      <Label htmlFor={`${id}-${key}`}>{tx('device-control', `limit.${key}`)}</Label>
      <Input
        id={`${id}-${key}`}
        inputMode="numeric"
        className="w-32 tabular"
        placeholder={tx('device-control', 'limit.none')}
        value={value[key]}
        aria-invalid={neither || minutesError(value[key]) !== undefined}
        aria-describedby={error === undefined ? undefined : `${id}-error`}
        onChange={(e) => {
          onChange({ ...value, [key]: e.target.value.trim() });
        }}
      />
    </div>
  );
  return (
    <div className="grid gap-3">
      <SwitchRow
        id={`${id}-on`}
        checked={value.on}
        onChange={(on) => {
          onChange({ ...value, on });
        }}
        title={tx('device-control', 'limit.title')}
        hint={tx('device-control', 'limit.hint')}
      />
      {value.on && (
        <div className="grid gap-3 rounded-lg border p-3">
          <div className="flex flex-wrap gap-3">
            {minutes('weekday')}
            {minutes('weekend')}
          </div>
          <div className="grid gap-1.5">
            <span className="text-sm font-medium">{tx('device-control', 'limit.count.label')}</span>
            <Segmented<LimitForm['count']>
              label={tx('device-control', 'limit.count.label')}
              value={value.count}
              onChange={(count) => {
                onChange({ ...value, count });
              }}
              options={[
                { value: 'active', label: tx('device-control', 'limit.count.active') },
                { value: 'session', label: tx('device-control', 'limit.count.session') },
              ]}
            />
            <p className="text-xs text-muted-foreground">
              {value.count === 'session'
                ? tx('device-control', 'limit.count.sessionHint', { then: value.then })
                : tx('device-control', 'limit.count.activeHint')}
            </p>
          </div>
          <div className="grid gap-1.5">
            <span className="text-sm font-medium">{tx('device-control', 'limit.then.label')}</span>
            <Segmented<LimitForm['then']>
              label={tx('device-control', 'limit.then.label')}
              value={value.then}
              onChange={(then) => {
                onChange({ ...value, then });
              }}
              options={[
                { value: 'internet', label: tx('device-control', 'limit.then.internet') },
                { value: 'apps', label: tx('device-control', 'limit.then.apps') },
              ]}
            />
          </div>
          {value.then === 'apps' && (
            <AppPicker
              label={tx('device-control', 'limit.then.apps')}
              chosen={value.apps}
              onChange={(chosen) => {
                onChange({ ...value, apps: chosen });
              }}
            />
          )}
          <SwitchRow
            id={`${id}-windowed`}
            checked={value.windowed}
            onChange={(windowed) => {
              onChange({ ...value, windowed });
            }}
            title={tx('device-control', 'limit.windowed.title')}
            hint={tx('device-control', 'limit.windowed.hint')}
          />
          {value.windowed && (
            <TimesFields
              id={`${id}-times`}
              value={value.times}
              onChange={(times) => {
                onChange({ ...value, times });
              }}
            />
          )}
          {error !== undefined && (
            <p id={`${id}-error`} className="text-xs font-medium text-destructive">
              {error}
            </p>
          )}
          <p className="text-xs text-muted-foreground">{tx('device-control', 'limit.powerNote')}</p>
        </div>
      )}
    </div>
  );
}
