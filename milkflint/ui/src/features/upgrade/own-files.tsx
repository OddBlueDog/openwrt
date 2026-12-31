import { tx } from '@/i18n/core';
// The user's own files, which an upgrade that keeps the settings leaves
// behind: a script, the keys in /root/.ssh. Those a scheduled task uses
// start ticked, because the task itself is kept.
import type { UseQueryResult } from '@tanstack/react-query';
import { CalendarClockIcon, CornerDownRightIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { formatBytes, listText } from '@/lib/format';
import { cn, errorMessage } from '@/lib/utils';
import { type filesShortOf, leadsNowhere, type OwnFile, type OwnFiles as Files, pathOf } from './model';
import { Said } from './parts';

/** Rows shown without scrolling. */
const LONG = 8;

/** Why one can't come along. */
function cantText(cant: NonNullable<OwnFile['cant']>): string {
  switch (cant) {
    case 'name':
      return tx('upgrade', 'files.cant.name');
    case 'disk':
      return tx('upgrade', 'files.cant.disk');
    case 'many':
      return tx('upgrade', 'files.cant.many');
    case 'size':
      return tx('upgrade', 'files.cant.size');
  }
}

function shortText(short: NonNullable<ReturnType<typeof filesShortOf>>): string {
  switch (short) {
    case 'memory':
      return tx('upgrade', 'files.tooMuch');
    case 'together':
      return tx('upgrade', 'files.tooMuchTogether');
    case 'storage':
      return tx('upgrade', 'files.tooMuchStorage');
  }
}

function Row({
  file,
  picked,
  nowhere,
  onPick,
}: {
  file: OwnFile;
  picked: boolean;
  /** a link to something that doesn't come along */
  nowhere: boolean;
  onPick: (on: boolean) => void;
}): ReactElement {
  const fits = file.cant === null;
  return (
    <li>
      <label className={cn('flex items-start gap-3 py-2.5 text-sm', fits && 'cursor-pointer')}>
        <input
          type="checkbox"
          className="mt-0.5 size-4 shrink-0 accent-primary"
          checked={picked}
          disabled={!fits}
          onChange={(e) => {
            onPick(e.target.checked);
          }}
        />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="flex flex-wrap items-baseline justify-between gap-x-4">
            <span className="min-w-0 font-mono text-xs leading-5 break-all">{pathOf(file)}</span>
            {fits && file.kind !== 'service' && file.kind !== 'link' && (
              <span className="text-muted-foreground tabular">
                {file.kind === 'folder' && `${tx('upgrade', 'files.count', { count: file.files })}, `}
                {formatBytes(file.size)}
              </span>
            )}
          </span>
          {file.scheduled && (
            <span className="flex items-center gap-1.5 font-medium">
              <CalendarClockIcon className="size-4 shrink-0" aria-hidden />
              {tx('upgrade', 'files.scheduled')}
            </span>
          )}
          {file.target !== null && (
            <span className="flex items-start gap-1.5 text-muted-foreground">
              <CornerDownRightIcon className="mt-0.5 size-4 shrink-0" aria-hidden />
              <span className="min-w-0 break-all">{tx('upgrade', 'files.link', { target: file.target })}</span>
            </span>
          )}
          {nowhere && <span className="font-medium">{tx('upgrade', 'files.nowhere')}</span>}
          {file.kind === 'service' && <span className="text-muted-foreground">{tx('upgrade', 'files.service')}</span>}
          {file.replaces && <span className="font-medium">{tx('upgrade', 'files.replaces')}</span>}
          {file.cant !== null && <span className="text-muted-foreground">{cantText(file.cant)}</span>}
        </span>
      </label>
    </li>
  );
}

/** The files, each with its box, and what else doesn't come along: that alone when there are none. */
export function OwnFiles({
  read,
  picks,
  short,
  changed,
  onPick,
}: {
  read: UseQueryResult<Files>;
  picks: ReadonlySet<string>;
  /** what there isn't enough of for those picked */
  short: ReturnType<typeof filesShortOf>;
  /** picked before, and not as they were any more, by path */
  changed: readonly string[];
  onPick: (path: string, on: boolean) => void;
}): ReactElement {
  const { data } = read;
  const notKept = <p className="text-sm text-muted-foreground">{tx('upgrade', 'files.notKept')}</p>;
  if (data?.known === true && data.files.length === 0 && changed.length === 0)
    return <div className="border-t pt-5">{notKept}</div>;
  const long = data !== undefined && data.files.length > LONG;
  return (
    <section aria-labelledby="up-files" className="flex flex-col gap-2 border-t pt-5">
      <h3 id="up-files" className="text-sm font-semibold">
        {tx('upgrade', 'files.title')}
      </h3>
      {changed.length > 0 && (
        <div role="alert">
          <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('upgrade', 'files.changed.title')}>
            <p>{tx('upgrade', 'files.changed.text')}</p>
            <p className="max-h-24 overflow-y-auto font-mono text-xs break-all">{listText(changed)}</p>
          </Note>
        </div>
      )}
      {read.isPending ? (
        <p className="text-sm text-muted-foreground">{tx('upgrade', 'files.looking')}</p>
      ) : data?.known !== true ? (
        <div className="flex flex-col items-start gap-2">
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('upgrade', 'files.unknown')}
          </Note>
          <Said>{data?.problem?.detail ?? (read.error === null ? null : errorMessage(read.error))}</Said>
          <Button
            variant="outline"
            size="sm"
            disabled={read.isFetching}
            onClick={() => {
              void read.refetch();
            }}
          >
            {tx('common', 'tryAgain')}
          </Button>
        </div>
      ) : (
        <>
          <p className="text-sm text-muted-foreground">
            {tx('upgrade', 'files.about')} {tx('upgrade', 'files.list')}
          </p>
          <ul className={cn('divide-y', long && 'max-h-96 overflow-y-auto border-y pr-2')}>
            {data.files.map((f) => (
              <Row
                key={f.path}
                file={f}
                picked={picks.has(f.path)}
                nowhere={leadsNowhere(data, picks, f)}
                onPick={(on) => {
                  onPick(f.path, on);
                }}
              />
            ))}
          </ul>
          {data.more > 0 && <p className="text-sm text-muted-foreground">{tx('upgrade', 'files.more', { count: data.more })}</p>}
          {short !== undefined && (
            <p role="alert" className="text-sm text-destructive">
              {shortText(short)}
            </p>
          )}
          {notKept}
        </>
      )}
    </section>
  );
}
