import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { FlaskConicalIcon, LoaderCircleIcon, PowerIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, type SyntheticEvent, useEffect, useRef, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { useLive } from '@/lib/query/use-live';
import { errorMessage } from '@/lib/utils';
import { type Bench, closeBench, coordinate, newCode, openBench } from './api';
import { benchQueries, useBenchWrite } from './queries';
import { BenchView } from './bench-view';
import { HistoryCard } from './history-card';
import { benchMember, useMember } from './member';

function Step({ n, title, children }: { n: number; title: string; children: ReactNode }): ReactElement {
  return (
    <li className="flex gap-3">
      <span
        className="flex size-6 shrink-0 items-center justify-center rounded-full border text-xs font-medium text-muted-foreground tabular"
        aria-hidden="true"
      >
        {n}
      </span>
      <span className="flex flex-col gap-0.5">
        <span className="text-sm font-medium">{title}</span>
        <span className="text-sm text-muted-foreground">{children}</span>
      </span>
    </li>
  );
}

function OpenCard({ onOpen }: { onOpen: (name: string) => Promise<void> }): ReactElement {
  const [name, setName] = useState(tx('test-bench', 'join.bench.unnamed'));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const submit = async (e: SyntheticEvent<HTMLFormElement>): Promise<void> => {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      await onOpen(name.trim() === '' ? tx('test-bench', 'join.bench.unnamed') : name.trim());
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  };
  return (
    <Card>
      <CardHeading title={tx('test-bench', 'open.title')} description={tx('test-bench', 'open.description')} />
      <CardContent className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_20rem] lg:gap-8">
        <ol className="flex flex-col gap-4">
          <Step n={1} title={tx('test-bench', 'open.step1.title')}>
            {tx('test-bench', 'open.step1.text')}
          </Step>
          <Step n={2} title={tx('test-bench', 'open.step2.title')}>
            {tx('test-bench', 'open.step2.text')}
          </Step>
          <Step n={3} title={tx('test-bench', 'open.step3.title')}>
            {tx('test-bench', 'open.step3.text')}
          </Step>
        </ol>
        <form
          onSubmit={(e) => void submit(e)}
          className="flex flex-col gap-3 self-start border-t pt-5 lg:border-t-0 lg:border-l lg:pt-0 lg:pl-8"
        >
          <div className="flex flex-col gap-2">
            <Label htmlFor="bench-name">{tx('test-bench', 'open.name')}</Label>
            <Input
              id="bench-name"
              value={name}
              maxLength={32}
              onChange={(e) => {
                setName(e.target.value);
              }}
            />
          </div>
          {error !== undefined && <p className="text-sm text-destructive">{error}</p>}
          <Button type="submit" disabled={busy}>
            <T
              ns="test-bench"
              k="page.openTheBench"
              values={{ value: busy ? <LoaderCircleIcon className="animate-spin" /> : <FlaskConicalIcon /> }}
            />
          </Button>
        </form>
      </CardContent>
    </Card>
  );
}

function CloseButton({ onClose }: { onClose: () => Promise<void> }): ReactElement {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  return (
    <>
      <Button
        type="button"
        variant="outline"
        onClick={() => {
          setOpen(true);
        }}
      >
        <PowerIcon /> {tx('test-bench', 'close.button')}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('test-bench', 'close.title')}</DialogTitle>
            <DialogDescription>{tx('test-bench', 'close.description')}</DialogDescription>
          </DialogHeader>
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
                void onClose().finally(() => {
                  setBusy(false);
                  setOpen(false);
                });
              }}
            >
              {tx('test-bench', 'close.button')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

/** This tab joins the open bench (once per bench), and coordinates it if nobody does. */
function useJoinOwnBench(bench: Bench | null | undefined, refresh: () => void): string | undefined {
  const member = benchMember();
  const state = useMember(member);
  const tried = useRef<string>(undefined);
  const [error, setError] = useState<string>();
  useEffect(() => {
    if (bench === null || bench === undefined || tried.current === bench.id) return;
    if (state.status === 'in' && state.bench === bench.id) return;
    tried.current = bench.id;
    void (async () => {
      try {
        if (!(member.remembers(bench.id) && (await member.resume()))) await member.join({ token: bench.token });
        const me = member.getState().me;
        if ((bench.coordinator === null || bench.coordinator === undefined) && me !== undefined) await coordinate(me);
        setError(undefined);
        refresh();
      } catch (err) {
        setError(errorMessage(err));
      }
    })();
  }, [bench, member, state.status, state.bench, refresh]);
  return error;
}

export function TestBenchPage(): ReactElement {
  const { data, error, loading, refresh } = useLive(benchQueries.status());
  // the bench's reads are asked again once each of these went through
  const write = useBenchWrite();
  const member = benchMember();
  const state = useMember(member);
  const bench = data?.bench;
  const joinError = useJoinOwnBench(bench, refresh);

  const header = (
    <PageHeader
      title={tx('test-bench', 'join.bench.unnamed')}
      description={tx('test-bench', 'header.description')}
      actions={
        bench !== undefined && bench !== null ? (
          <CloseButton
            onClose={async () => {
              await write.mutateAsync(closeBench);
            }}
          />
        ) : undefined
      }
    />
  );

  if (data === undefined) {
    return (
      <>
        {header}
        {error !== undefined && !loading ? <LoadError error={error} retry={refresh} /> : <FormSkeleton />}
      </>
    );
  }

  return (
    <>
      {header}
      {bench === null || bench === undefined ? (
        <div className="flex flex-col gap-4">
          <OpenCard
            onOpen={async (name) => {
              await write.mutateAsync(() => openBench(name, false));
            }}
          />
          <HistoryCard reader={{ admin: true }} />
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          {joinError !== undefined && (
            <Alert variant="destructive">
              <TriangleAlertIcon />
              <AlertTitle>{tx('test-bench', 'joinOwn.title')}</AlertTitle>
              <AlertDescription>
                <T ns="test-bench" k="page.reloadThePageToTryAgainOr" values={{ joinError }} />
              </AlertDescription>
            </Alert>
          )}
          <BenchView
            member={member}
            state={state}
            admin={{
              token: bench.token,
              code: bench.code,
              codeDisabled: bench.code_disabled,
              onNewCode: async () => {
                await write.mutateAsync(newCode);
              },
              onTakeOver: async () => {
                const me = state.me;
                if (me !== undefined) await write.mutateAsync(() => coordinate(me));
              },
            }}
          />
          <HistoryCard reader={{ admin: true }} />
        </div>
      )}
    </>
  );
}
