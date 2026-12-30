import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { FileUpIcon, LoaderCircleIcon, Trash2Icon, XIcon } from 'lucide-react';
import { type ChangeEvent, type ReactElement, useRef, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { useLive } from '@/lib/query/use-live';
import { formatBytes } from '@/lib/format';
import { cn, errorMessage } from '@/lib/utils';
import { deleteRun, type RunSummary } from './api';
import { parseExport } from './export';
import { clockText } from './phases';
import { benchQueries, useBenchWrite, useRunData } from './queries';
import type { RunData, RunReader } from './run-data';
import { RunReport } from './run-report';

const when = (epoch: number): string =>
  new Date(epoch * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });

function DeleteButton({ run, onDeleted }: { run: RunSummary; onDeleted: () => void }): ReactElement {
  // the list of runs is asked again once it went through
  const write = useBenchWrite();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  return (
    <>
      <Button
        type="button"
        size="icon"
        variant="ghost"
        className="size-8 text-muted-foreground"
        aria-label={tx('test-bench', 'history.delete.label')}
        onClick={() => {
          setOpen(true);
        }}
      >
        <Trash2Icon />
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('test-bench', 'history.delete.title')}</DialogTitle>
            <DialogDescription>
              {run.plan ?? tx('test-bench', 'bench.run.theRun')} {tx('test-bench', 'historyCard.of')} {when(run.created_wall)}{' '}
              {tx('test-bench', 'historyCard.goesFromTheRouterForEveryDevice')}
            </DialogDescription>
          </DialogHeader>
          {error !== undefined && <p className="text-sm text-destructive">{error}</p>}
          <DialogFooter>
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                setOpen(false);
              }}
            >
              {tx('test-bench', 'history.delete.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              disabled={busy}
              onClick={() => {
                setBusy(true);
                write
                  .mutateAsync(() => deleteRun(run.id))
                  .then(
                    () => {
                      setBusy(false);
                      setOpen(false);
                      onDeleted();
                    },
                    (err: unknown) => {
                      setBusy(false);
                      setError(errorMessage(err));
                    },
                  );
              }}
            >
              {tx('test-bench', 'history.delete.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

/**
 * The runs the router keeps (the last few, until it restarts), newest
 * first: open one's report again, delete one (the admin), or open a file
 * downloaded earlier. A member sees its own bench's runs.
 */
export function HistoryCard({ reader }: { reader: RunReader }): ReactElement {
  const admin = 'admin' in reader;
  const { data: runs, error } = useLive(benchQueries.runs(reader));
  const [openId, setOpenId] = useState<string>();
  const [file, setFile] = useState<{ data: RunData; name: string; exported: string }>();
  const [fileError, setFileError] = useState<string>();
  const input = useRef<HTMLInputElement>(null);
  const { data, error: loadError } = useRunData(reader, openId ?? '', openId !== undefined);

  const onFile = (e: ChangeEvent<HTMLInputElement>): void => {
    const f = e.target.files?.[0];
    e.target.value = '';
    if (f === undefined) return;
    f.text()
      .then((text) => {
        const x = parseExport(text);
        setFile({ data: x.data, name: f.name, exported: x.exported });
        setOpenId(undefined);
        setFileError(undefined);
      })
      .catch((err: unknown) => {
        setFileError(errorMessage(err));
      });
  };

  const list = runs ?? [];
  return (
    <Card>
      <CardHeading
        title={tx('test-bench', 'history.title')}
        description={tx('test-bench', 'history.description')}
        action={
          <>
            <input ref={input} type="file" accept="application/json,.json" className="hidden" onChange={onFile} />
            <Button type="button" size="sm" variant="outline" onClick={() => input.current?.click()}>
              <FileUpIcon /> {tx('test-bench', 'history.openFile')}
            </Button>
          </>
        }
      />
      <CardContent className="flex flex-col gap-4">
        {fileError !== undefined && (
          <p className="text-sm text-destructive">
            <T ns="test-bench" k="historyCard.couldntOpenTheFile" values={{ fileError }} />
          </p>
        )}
        {runs === undefined ? (
          error !== undefined ? (
            <p className="text-sm text-destructive">
              <T ns="test-bench" k="historyCard.couldntReadTheRuns" values={{ value: errorMessage(error) }} />
            </p>
          ) : (
            <p className="flex items-center gap-2 text-sm text-muted-foreground">
              <LoaderCircleIcon className="size-4 animate-spin" /> {tx('test-bench', 'history.readingRuns')}
            </p>
          )
        ) : list.length === 0 ? (
          <p className="text-sm text-muted-foreground">{tx('test-bench', 'history.none')}</p>
        ) : (
          <ul className="-mx-5 flex flex-col divide-y border-t">
            {list.map((r) => {
              const on = r.ended === undefined || r.ended === null;
              const shown = openId === r.id;
              return (
                <li key={r.id} className={cn('flex flex-wrap items-center gap-x-4 gap-y-2 px-5 py-2.5', shown && 'bg-muted/40')}>
                  <div className="flex min-w-0 flex-1 flex-col">
                    <span className="flex flex-wrap items-center gap-2 text-sm font-medium">
                      <span className="min-w-0 break-words">{r.plan ?? tx('test-bench', 'bench.run.title')}</span>
                      {r.dry === true && <Badge variant="secondary">{tx('test-bench', 'history.rehearsal')}</Badge>}
                      {on && <Badge variant="success">{tx('test-bench', 'history.onNow')}</Badge>}
                      {!on && r.ended !== 'completed' && (
                        <Badge variant="warning">{tx('test-bench', 'status.run.endedEarly')}</Badge>
                      )}
                    </span>
                    <span className="text-xs break-words text-muted-foreground">
                      {when(r.created_wall)}
                      {r.length !== undefined && r.length !== null && ` · ${clockText(r.length)}`} · {r.members.join(', ')} ·{' '}
                      {formatBytes(r.bytes)}
                    </span>
                  </div>
                  <div className="flex items-center gap-1">
                    <Button
                      type="button"
                      size="sm"
                      variant={shown ? 'secondary' : 'outline'}
                      disabled={on}
                      onClick={() => {
                        setOpenId(shown ? undefined : r.id);
                        setFile(undefined);
                      }}
                    >
                      {shown ? tx('test-bench', 'history.close') : tx('test-bench', 'history.open')}
                    </Button>
                    {admin && !on && (
                      <DeleteButton
                        run={r}
                        onDeleted={() => {
                          if (shown) setOpenId(undefined);
                        }}
                      />
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
        {openId !== undefined &&
          (data !== undefined ? (
            <RunReport data={data} />
          ) : loadError !== undefined ? (
            <p className="text-sm text-destructive">
              <T ns="test-bench" k="historyCard.couldntReadTheRun" values={{ loadError }} />
            </p>
          ) : (
            <p className="flex items-center gap-2 text-sm text-muted-foreground">
              <LoaderCircleIcon className="size-4 animate-spin" /> {tx('test-bench', 'history.readingRun')}
            </p>
          ))}
        {file !== undefined && (
          <div className="flex flex-col gap-3">
            <div className="-mx-5 flex items-center justify-between gap-2 border-y bg-muted/40 px-5 py-2 text-sm">
              <span className="min-w-0 truncate">
                <span className="font-medium">{file.data.meta.schedule.name ?? tx('test-bench', 'bench.run.title')}</span>{' '}
                <span className="text-muted-foreground">
                  <T
                    ns="test-bench"
                    k="historyCard.ofFrom"
                    values={{ value: when(file.data.meta.created_wall), name: file.name }}
                  />
                </span>
              </span>
              <Button
                type="button"
                size="icon"
                variant="ghost"
                className="size-8"
                aria-label={tx('test-bench', 'history.file.close')}
                onClick={() => {
                  setFile(undefined);
                }}
              >
                <XIcon />
              </Button>
            </div>
            <RunReport
              data={file.data}
              note={tx('test-bench', 'historyCard.fromAFileSavedTheChecksUse', {
                value: new Date(file.exported).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }),
              })}
            />
          </div>
        )}
      </CardContent>
    </Card>
  );
}
