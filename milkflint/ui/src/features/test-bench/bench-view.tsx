import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { CrownIcon, WifiOffIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { errorMessage } from '@/lib/utils';
import { handoff, kick, rename, startRun } from './api';
import { useBenchWrite } from './queries';
import { Arrowed } from '@/components/dir';
import { InviteCard } from './invite-card';
import type { BenchMember, MemberState } from './member';
import { type MemberActions, type MemberEntry, MemberList } from './member-card';
import { PlanCard } from './plan-card';
import { phaseStyle } from './phases';
import { RunCard } from './run-card';
import { devicesStatus, namesText, runOn as isRunOn, runStatus } from './summary';

export interface AdminControls {
  token: string;
  code: string;
  codeDisabled: boolean;
  onNewCode: () => Promise<void>;
  /** make this tab's member the coordinator again */
  onTakeOver: () => Promise<void>;
}

/** One part of the answer: what it is, its state as a status word, a line, and an action. */
function Cell({
  title,
  status,
  children,
  action,
}: {
  title: string;
  status: ReactNode;
  children: ReactNode;
  action?: ReactNode;
}): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-2 p-5">
      <h2 className="text-sm font-medium text-muted-foreground">{title}</h2>
      <div className="flex min-h-6 flex-wrap items-center gap-2">{status}</div>
      <p className="text-sm text-foreground">{children}</p>
      {action}
    </div>
  );
}

/** The bench now, on top: who has joined, where a run is, and who runs the bench. */
function BenchAnswer({
  state,
  isCoordinator,
  coordinatorName,
  admin,
}: {
  state: MemberState;
  isCoordinator: boolean;
  coordinatorName: string | undefined;
  admin: AdminControls | undefined;
}): ReactElement {
  const [failed, setFailed] = useState<string>();
  const p = state.poll;
  const members = p?.members ?? [];
  const devices = devicesStatus(members);
  const run = p?.run ?? undefined;
  const status = runStatus(run);
  const on = isRunOn(run);
  const schedule = state.schedule;
  const phase =
    on && state.run !== undefined && state.run.id === run?.id && schedule !== undefined && state.phase >= 0
      ? schedule.phases[state.phase]
      : undefined;
  // the run card below has this run's report; otherwise it's under Past runs
  const shown = state.run !== undefined && state.run.id === run?.id;
  const name = shown ? schedule?.name : undefined;
  const runText = !on ? (
    run?.state === 'done' || run?.state === 'collecting' ? (
      tx('test-bench', 'benchView.itsReportIs', {
        value: name ?? tx('test-bench', 'bench.run.lastRun'),
        value2: shown ? tx('test-bench', 'benchView.below') : tx('test-bench', 'benchView.underPastRuns'),
      })
    ) : isCoordinator ? (
      tx('test-bench', 'bench.run.pickPlan')
    ) : (
      tx('test-bench', 'bench.run.waitForStart')
    )
  ) : phase !== undefined ? (
    <>
      {name ?? tx('test-bench', 'bench.run.theRun')}: <Arrowed text={phase.label ?? phaseStyle[phase.kind].name} />{' '}
      {tx('test-bench', 'benchView.nowAnyDeviceCanStopIt')}
    </>
  ) : (
    tx('test-bench', 'bench.run.stop', { name: name ?? tx('test-bench', 'bench.run.theRun') })
  );
  return (
    <Card className="gap-0 py-0">
      <div className="grid divide-y md:grid-cols-3 md:divide-x md:divide-y-0">
        <Cell title={tx('test-bench', 'bench.devices.title')} status={<Badge variant={devices.tone}>{devices.text}</Badge>}>
          {members.length === 0
            ? isCoordinator
              ? tx('test-bench', 'bench.devices.addOthers')
              : tx('test-bench', 'bench.devices.none')
            : tx('test-bench', 'benchView.joined', {
                names: namesText(members.map((m) => m.name)),
                count: members.length,
              })}
        </Cell>
        <Cell title={tx('test-bench', 'bench.run.title')} status={<Badge variant={status.tone}>{status.text}</Badge>}>
          {runText}
        </Cell>
        <Cell
          title={tx('test-bench', 'bench.coordinator.title')}
          status={
            coordinatorName === undefined ? (
              <Badge variant="warning">{tx('test-bench', 'bench.coordinator.nobody')}</Badge>
            ) : (
              <span className="inline-flex items-center gap-1.5 text-sm font-medium">
                <CrownIcon className="size-4 text-muted-foreground" aria-hidden="true" />
                {isCoordinator ? tx('test-bench', 'benchView.you', { coordinatorName }) : coordinatorName}
              </span>
            )
          }
          action={
            !isCoordinator && admin !== undefined ? (
              <>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  className="w-fit"
                  onClick={() => {
                    setFailed(undefined);
                    admin.onTakeOver().catch((err: unknown) => {
                      setFailed(errorMessage(err));
                    });
                  }}
                >
                  <CrownIcon /> {tx('test-bench', 'bench.coordinator.takeOver')}
                </Button>
                {failed !== undefined && <p className="text-xs text-destructive">{failed}</p>}
              </>
            ) : undefined
          }
        >
          <T
            ns="test-bench"
            k="benchView.anyDeviceCanStopARun"
            values={{
              value:
                coordinatorName === undefined
                  ? tx('test-bench', 'benchView.nobodyPicksThePlanOrStartsRuns')
                  : tx('test-bench', 'benchView.picksThePlanAndStartsRuns'),
            }}
          />
        </Cell>
      </div>
    </Card>
  );
}

/** The bench as a member sees it: what's true now, the run, the devices, and for the coordinator the invite and the plan. */
export function BenchView({
  member,
  state,
  admin,
}: {
  member: BenchMember;
  state: MemberState;
  admin?: AdminControls;
}): ReactElement {
  const p = state.poll;
  const me = state.me;
  const sid = member.session;
  // a member's writes, with its own session: the bench's reads are asked again once each went through
  const write = useBenchWrite();
  const coordinatorId = p?.bench.coordinator ?? undefined;
  const isCoordinator = me !== undefined && coordinatorId === me;
  const members = p?.members ?? [];
  const coordinatorName = members.find((m) => m.id === coordinatorId)?.name;
  const runOn = isRunOn(p?.run);
  const token = admin?.token ?? p?.bench.token ?? undefined;
  const code = admin?.code ?? p?.bench.code ?? undefined;
  const schedule = state.schedule;
  const inviting = isCoordinator && token !== undefined && code !== undefined;

  const actionsFor = (id: string): MemberActions => {
    if (sid === undefined) return {};
    const a: MemberActions = {};
    if (id === me || isCoordinator) {
      a.rename = async (name) => {
        await write.mutateAsync(() => rename(sid, name, id === me ? undefined : id));
      };
    }
    if (isCoordinator && id !== me) {
      a.makeCoordinator = async () => {
        await write.mutateAsync(() => handoff(sid, id));
      };
      a.remove = async () => {
        await write.mutateAsync(() => kick(sid, id));
      };
    }
    return a;
  };
  const entries: MemberEntry[] = members.map((m) => {
    const phase = runOn && m.phase !== undefined && m.phase !== null && m.phase >= 0 ? schedule?.phases[m.phase] : undefined;
    return {
      m,
      me: m.id === me,
      coordinator: m.id === coordinatorId,
      phaseLabel: phase === undefined ? undefined : (phase.label ?? undefined),
      actions: actionsFor(m.id),
    };
  });

  return (
    <div className="flex flex-col gap-4">
      {state.pollError !== undefined && (
        <Alert variant="warning">
          <WifiOffIcon />
          <AlertTitle>{tx('test-bench', 'bench.unreachable.title')}</AlertTitle>
          <AlertDescription>
            <T ns="test-bench" k="benchView.tryingAgainEverySecondARunThis" values={{ pollError: state.pollError }} />
          </AlertDescription>
        </Alert>
      )}
      {p !== undefined && (
        <BenchAnswer state={state} isCoordinator={isCoordinator} coordinatorName={coordinatorName} admin={admin} />
      )}
      {state.run !== undefined && <RunCard member={member} state={state} />}
      <div className={inviting ? 'grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]' : 'flex flex-col gap-4'}>
        <Card className="gap-0 overflow-hidden pb-0">
          <CardHeading
            title={tx('test-bench', 'benchView.devices', { length: String(members.length) })}
            description={tx('test-bench', 'bench.devices.card.description')}
          />
          <div className="mt-4">
            {members.length === 0 ? (
              <p className="border-t px-5 py-4 text-sm text-muted-foreground">
                <T
                  ns="test-bench"
                  k="benchView.noDevicesYet"
                  values={{ value: inviting ? tx('test-bench', 'benchView.scanTheQRCodeWithAnotherDevice') : '.' }}
                />
              </p>
            ) : (
              <MemberList entries={entries} />
            )}
          </div>
        </Card>
        {inviting && (
          <InviteCard
            token={token}
            code={code}
            codeDisabled={admin?.codeDisabled ?? p?.bench.code_disabled === true}
            onNewCode={admin?.onNewCode}
          />
        )}
      </div>
      {isCoordinator && sid !== undefined && (
        <PlanCard
          members={members}
          shaper={p?.bench.shaper}
          busy={runOn}
          onStart={async (s) => {
            await write.mutateAsync(() => startRun(sid, s));
          }}
        />
      )}
    </div>
  );
}
