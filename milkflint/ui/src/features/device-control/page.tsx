import { tx, useT } from '@/i18n';
// The Device control page: when devices may use the internet, a group of
// them (one person's, the games consoles) or a single device. It opens on the
// answer (what's off now and until when, what changes next, what's online),
// then a card for each group and device with its state, its week and the two
// everyday actions, Pause and Extra time. Their
// times are firewall rules (the Firewall page shows the same ones), saved
// through UCI with fw4's check; pause and extra time are set on the router
// at once, with no reload. #/device-control/<mac> opens on that device.
import { ClockAlertIcon, InfoIcon, MonitorSmartphoneIcon, PlusIcon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { useLive } from '@/lib/query/use-live';
import type { Change } from '@/lib/api/uci';
import { formatBytes, listText } from '@/lib/format';
import { pageLink, useSubPath } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { choiceOf, filteringWords, filterOn } from '../dnsfilter/choice';
import { useFiltering } from '../dnsfilter/queries';
import { UnappliedNote } from '../dnsfilter/unapplied-note';
import { networkName } from '../dnsfilter/who';
import { ConfirmDialog } from '../firewall/parts';
import { adguardOf, clockOf, type DcData, type DcDevice, type DcStatus, giveExtra, overridesOf, pause, resume } from './api';
import {
  atText,
  type Clock,
  deviceRules,
  type ExtraChoice,
  extraUntil,
  morningAfter,
  NO_OVERRIDES,
  type PauseChoice,
  pauseUntil,
  personChanges,
  type PersonForm,
  stateText,
} from './model';
import { type Choices, PersonCard } from './person-card';
import { deviceControlQueries, useDeviceAction } from './queries';
import { PersonSheet, type SheetData } from './person-sheet';
import { type AppChoices, LimitsPart } from './limits-part';
import { blockedByOlder, type Entry, entries, entryState, weekSpans } from './view';

/** Which card has its choices open, and which of them. */
type Open = { key: string; which: Choices | AppChoices } | undefined;

type Sheet = { entry: Entry | undefined; kind: 'person' | 'device'; devices?: string[] } | undefined;

/** The router's clock now: its last answer, moved on by the time since (checked every 20 s). */
function useClock(status: DcStatus | undefined, fetched: number): Clock | undefined {
  const [nowMs, setNowMs] = useState(fetched);
  useEffect(() => {
    const t = window.setInterval(() => {
      setNowMs(Date.now());
    }, 20_000);
    return () => {
      window.clearInterval(t);
    };
  }, []);
  if (status === undefined) return undefined;
  const c = clockOf(status);
  return { ...c, now: c.now + Math.max(0, Math.floor((Math.max(nowMs, fetched) - fetched) / 1000)) };
}

/** A name without the bits devices add to it ("Sams-iPhone.lan", "sams iphone"), for spotting the same device. */
function plainName(n: string | undefined): string {
  return (n ?? '')
    .toLowerCase()
    .replace(/\.lan$/, '')
    .replace(/[^a-z0-9]/g, '');
}

/** Clock trouble, in words: not set from the internet, not set yet, or far from this device's clock. */
function clockTrouble(s: DcStatus, fetched: number): string | undefined {
  if (!s.clock.ntp) return tx('device-control', 'clock.noNtp');
  if (s.clock.synced === false) return tx('device-control', 'clock.notSynced');
  const drift = Math.abs(s.now - fetched / 1000);
  if (drift > 300) return tx('device-control', 'clock.drift', { n: Math.round(drift / 60) });
  return undefined;
}

export function DeviceControlPage(): ReactElement {
  const t = useT('device-control');
  const sub = useSubPath();
  const { data, error, refetch } = useQuery(deviceControlQueries.settings());
  const status = useLive(deviceControlQueries.status());
  // when the status last answered: the router's clock moves on from there
  const [mounted] = useState(() => Date.now());
  const fetched = status.at ?? mounted;
  const who = useQuery(deviceControlQueries.me());
  const me = who.data?.mac;
  const refreshStatus = status.refresh;
  // a save refreshes every read itself (useApply)
  const { state: saveState, apply } = useApply();
  const action = useDeviceAction();
  const [actState, setActState] = useState<ApplyState>({ phase: 'idle' });
  const [lastShown, setLastShown] = useState<'save' | 'act'>('save');
  const [sheet, setSheet] = useState<Sheet>();
  const [deleting, setDeleting] = useState<Entry>();
  const [open, setOpen] = useState<Open>();
  const [busy, setBusy] = useState(false);
  const clock = useClock(status.data, fetched);

  const deviceMap = useMemo(() => new Map((data?.devices ?? []).map((d) => [d.mac, d])), [data]);
  const deviceName = useCallback((mac: string) => deviceMap.get(mac)?.name, [deviceMap]);
  const list = useMemo(
    () => (data === undefined ? [] : entries(data.fw.cfg, data.fw.sections, data.people, deviceName)),
    [data, deviceName],
  );
  const rules = useMemo(() => (data === undefined ? [] : deviceRules(data.fw.cfg)), [data]);
  const overrides = status.data === undefined ? NO_OVERRIDES : overridesOf(status.data);

  // #/device-control/<mac>: that device's card, or a sheet to set it up (once for each)
  const handled = useRef('');
  const ready = data !== undefined && status.data !== undefined;
  useEffect(() => {
    if (!ready || sub === '' || sub === handled.current) return;
    handled.current = sub;
    const mac = decodeURIComponent(sub).toLowerCase();
    const e = list.find((x) => x.macs.includes(mac) || x.key === mac);
    // after this render, once the cards are drawn (not cancelled by a re-render: it's done once)
    window.setTimeout(() => {
      if (e !== undefined) document.getElementById(`dc-${e.key}`)?.scrollIntoView({ block: 'center' });
      else if (/^([0-9a-f]{2}:){5}[0-9a-f]{2}$/.test(mac)) setSheet({ entry: undefined, kind: 'device', devices: [mac] });
    }, 0);
  }, [ready, sub, list]);

  const act = async (what: string, run: () => Promise<void>): Promise<void> => {
    setBusy(true);
    setLastShown('act');
    setActState({ phase: 'applying' });
    try {
      await action.mutateAsync(run);
      setActState({ phase: 'done', nothingChanged: false, note: what });
      setOpen(undefined);
    } catch (err) {
      setActState({ phase: 'failed', message: errorMessage(err) });
    } finally {
      setBusy(false);
    }
  };

  // after a save fw4 loads the rules and sets for a few seconds: no "not ready" warning meanwhile
  const [settling, setSettling] = useState(false);
  const save = (changes: Change[]): Promise<ApplyState> => {
    setLastShown('save');
    setSettling(true);
    window.setTimeout(() => {
      setSettling(false);
      refreshStatus();
    }, 20_000);
    return apply(changes);
  };
  // the sheet's save: it closes once that went through, and keeps the failure on screen when it didn't
  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await save(changes);
    if (end.phase === 'failed') return end.message;
    setSheet(undefined);
    return undefined;
  };

  const sheetData = (d: DcData, s: DcStatus | undefined): SheetData => ({
    cfg: d.fw.cfg,
    firewall: d.fw.sections,
    milkflint: d.milkflint,
    people: d.people,
    devices: d.devices.map((x) => ({ ...x, seen: s?.seen[x.mac] })),
    guestZones: d.guestZones,
    adguard: adguardOf(s),
    intercept: d.intercept,
    blockDot: d.blockDot,
  });

  const shownState = lastShown === 'save' ? saveState : actState;

  return (
    <>
      <PageHeader title={t('header.title')} description={t('header.description')} />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={shownState} />
        {error !== null && data === undefined ? (
          <LoadError
            error={error}
            retry={() => {
              void refetch();
            }}
          />
        ) : data === undefined ? (
          <FormSkeleton />
        ) : (
          <Body
            onRun={(done, run) => {
              void act(done, run);
            }}
            data={data}
            list={list}
            rules={rules}
            status={status.data}
            settling={settling}
            fetched={fetched}
            clock={clock}
            overrides={overrides}
            deviceMap={deviceMap}
            me={me}
            busy={busy}
            open={open}
            setOpen={setOpen}
            onAdd={(kind, devices) => {
              setSheet({ entry: undefined, kind, ...(devices === undefined ? {} : { devices }) });
            }}
            onEdit={(e) => {
              setSheet({ entry: e, kind: e.person?.name === undefined ? 'device' : 'person' });
            }}
            onAddDevice={(e, mac) => {
              if (e.person === undefined) return;
              const own = e.own;
              const form: PersonForm = {
                name: e.person.name,
                devices: [...e.person.devices, mac],
                windows: own?.windows ?? [],
                always: own?.always === true,
                ...choiceOf(e.person),
                guest: e.person.guest,
              };
              void save(
                personChanges(e.person.id, form, {
                  cfg: data.fw.cfg,
                  firewall: data.fw.sections,
                  milkflint: data.milkflint,
                  deviceName,
                }),
              );
            }}
            onPause={(e, choice) => {
              if (clock === undefined) return;
              const until = pauseUntil(choice, e.own?.windows ?? [], clock);
              void act(
                until === null
                  ? tx('device-control', 'page.isPausedUntilYouResume', { title: e.title })
                  : tx('device-control', 'page.isPausedUntil', { title: e.title, value: atText(until, clock) }),
                () => pause(e.macs, until),
              );
            }}
            onExtra={(e, choice, mac) => {
              if (clock === undefined) return;
              const until = extraUntil(choice, mac, rules, clock);
              if (until === undefined) return;
              void act(tx('device-control', 'page.hasExtraTimeUntil', { title: e.title, value: atText(until, clock) }), () =>
                giveExtra(e.macs, until),
              );
            }}
            onResume={(e) => {
              void act(tx('device-control', 'page.theTimesForApplyAgain', { title: e.title }), () => resume(e.macs));
            }}
          />
        )}
      </div>
      {data !== undefined && sheet !== undefined && (
        <PersonSheet
          data={sheetData(data, status.data)}
          entry={sheet.entry}
          kind={sheet.kind}
          me={me}
          deviceName={deviceName}
          initialDevices={sheet.devices}
          onClose={() => {
            setSheet(undefined);
          }}
          onSubmit={submit}
          onDelete={
            sheet.entry?.person === undefined
              ? undefined
              : () => {
                  setDeleting(sheet.entry);
                  setSheet(undefined);
                }
          }
        />
      )}
      {data !== undefined && deleting?.person !== undefined && (
        <ConfirmDialog
          title={t('delete.title', { name: deleting.title })}
          action={t('delete.action')}
          onClose={() => {
            setDeleting(undefined);
          }}
          onConfirm={() => {
            const p = deleting.person;
            setDeleting(undefined);
            if (p === undefined) return;
            void save(
              personChanges(p.id, undefined, {
                cfg: data.fw.cfg,
                firewall: data.fw.sections,
                milkflint: data.milkflint,
                deviceName,
              }),
            );
            // a pause or extra time of theirs ends with them
            if (p.devices.some((m) => overrides.paused.has(m) || overrides.extra.has(m))) action.mutate(() => resume(p.devices));
          }}
        >
          <span>{t('delete.body')}</span>
        </ConfirmDialog>
      )}
    </>
  );
}

function Body({
  onRun,
  data,
  list,
  rules,
  status,
  settling,
  fetched,
  clock,
  overrides,
  deviceMap,
  me,
  busy,
  open,
  setOpen,
  onAdd,
  onEdit,
  onAddDevice,
  onPause,
  onExtra,
  onResume,
}: {
  onRun: (done: string, run: () => Promise<void>) => void;
  data: DcData;
  list: Entry[];
  rules: ReturnType<typeof deviceRules>;
  status: DcStatus | undefined;
  /** a save was just applied: fw4 may still be loading it */
  settling: boolean;
  fetched: number;
  clock: Clock | undefined;
  overrides: ReturnType<typeof overridesOf>;
  deviceMap: ReadonlyMap<string, DcDevice>;
  me: string | undefined;
  busy: boolean;
  open: Open;
  setOpen: (o: Open) => void;
  onAdd: (kind: 'person' | 'device', devices?: string[]) => void;
  onEdit: (e: Entry) => void;
  onAddDevice: (e: Entry, mac: string) => void;
  onPause: (e: Entry, c: PauseChoice) => void;
  onExtra: (e: Entry, c: ExtraChoice, mac: string) => void;
  onResume: (e: Entry) => void;
}): ReactElement {
  const t = useT('device-control');
  // as saved, until its status says whether it runs
  const filtered = filterOn(data.milkflint);
  const filtering = useFiltering() ?? filtered;
  const states =
    clock === undefined ? [] : list.map((e) => ({ e, st: entryState(e, rules, overrides, clock, status?.limits[e.key]) }));
  const off = states.filter((x) => x.st.blocked || x.st.partly);
  const [first] = off;
  const trouble = status === undefined ? undefined : clockTrouble(status, fetched);

  // devices on Guest Wi-Fi with the same name as one of a person's: likely the same phone, with a new address
  const strays = data.devices.flatMap((d) => {
    if (!d.guest || list.some((e) => e.macs.includes(d.mac))) return [];
    const name = plainName(d.name);
    if (name === '') return [];
    const owner = list.find(
      (e) => e.person?.name !== undefined && e.macs.some((m) => m !== d.mac && plainName(deviceMap.get(m)?.name) === name),
    );
    return owner === undefined ? [] : [{ d, owner }];
  });

  const usageOf = (e: Entry): number | undefined => {
    const t = status?.today;
    if (t === null || t === undefined) return undefined;
    let sum = 0;
    for (const m of e.macs) {
      const v = t.devices[m];
      if (v !== undefined) sum += v[0] + v[1];
    }
    return sum;
  };

  const next = states
    .filter((x) => typeof x.st.state.until === 'number')
    .sort((a, b) => (a.st.state.until ?? 0) - (b.st.state.until ?? 0))[0];
  const nextAt = typeof next?.st.state.until === 'number' ? next.st.state.until : undefined;
  const online = data.devices.filter((d) => d.online).length;
  const peopleDevices = new Set(list.flatMap((e) => e.macs));
  const onlineTheirs = data.devices.filter((d) => d.online && peopleDevices.has(d.mac)).length;
  const usedToday = list.reduce((a, e) => a + (usageOf(e) ?? 0), 0);
  const today = status?.today ?? undefined;
  const since =
    today !== undefined && clock !== undefined && today.since > today.midnight + 60 ? atText(today.since, clock) : undefined;

  if (list.length === 0) {
    return (
      <>
        {trouble !== undefined && <ClockAlert text={trouble} />}
        <Card className="items-start gap-3 px-6 py-8">
          <span aria-hidden="true" className="grid size-12 place-items-center rounded-full bg-muted text-muted-foreground">
            <MonitorSmartphoneIcon className="size-6" />
          </span>
          <h2 className="text-lg font-semibold">{t('empty.title')}</h2>
          <p className="max-w-prose text-sm text-muted-foreground">{t('empty.body')}</p>
          <div className="mt-1 flex flex-wrap gap-2">
            <Button
              size="lg"
              className="h-11"
              onClick={() => {
                onAdd('person');
              }}
            >
              <PlusIcon /> {t('add.group')}
            </Button>
            <Button
              size="lg"
              variant="outline"
              className="h-11"
              onClick={() => {
                onAdd('device');
              }}
            >
              <PlusIcon /> {t('add.device')}
            </Button>
          </div>
        </Card>
        <OutOfScope />
      </>
    );
  }

  return (
    <>
      <Answer columns={3} label={t('answer.label')}>
        <AnswerCell
          title={t('answer.now.title')}
          value={
            <Figure className="whitespace-normal">
              {clock === undefined
                ? t('answer.now.checking')
                : first === undefined
                  ? t('answer.now.allOn')
                  : t('answer.now.entry', { name: first.e.title, state: stateText(first.st.state, clock, 'mid') })}
            </Figure>
          }
        >
          {clock !== undefined && off.length > 1
            ? off
                .slice(1)
                .map((x) => t('answer.now.entry', { name: x.e.title, state: stateText(x.st.state, clock, 'mid') }))
                .join(' · ')
            : first === undefined
              ? t('answer.now.nothing')
              : t('answer.now.rest')}
        </AnswerCell>
        <AnswerCell
          title={t('answer.next.title')}
          value={<Figure>{clock === undefined || nextAt === undefined ? t('answer.next.none') : atText(nextAt, clock)}</Figure>}
        >
          {next === undefined
            ? t('answer.next.noTimes')
            : next.st.blocked
              ? t('answer.next.on', { name: next.e.title })
              : t('answer.next.off', { name: next.e.title })}
        </AnswerCell>
        <AnswerCell
          title={t('answer.online.title')}
          value={<Figure>{t('answer.online.value', { n: onlineTheirs, total: peopleDevices.size })}</Figure>}
        >
          {t('answer.online.text', {
            online,
            used: today !== undefined && usedToday > 0 ? 'yes' : 'no',
            bytes: formatBytes(usedToday),
            since: since === undefined ? 'no' : 'yes',
            at: since ?? '',
          })}
        </AnswerCell>
      </Answer>

      {trouble !== undefined && <ClockAlert text={trouble} />}
      <UnappliedNote
        name={(id) => list.find((e) => e.key === id)?.title ?? networkName(id.replace(/^net_/, ''), data.milkflint)}
      />
      {status !== undefined && !status.ready && !settling && (
        <Alert variant="warning">
          <ClockAlertIcon />
          <AlertTitle>{t('notReady.title')}</AlertTitle>
          <AlertDescription>{t('notReady.body')}</AlertDescription>
        </Alert>
      )}
      {strays.map(({ d, owner }) => (
        <Alert key={d.mac} variant="info">
          <InfoIcon />
          <AlertTitle>{t('stray.title', { name: d.name ?? d.mac })}</AlertTitle>
          <AlertDescription>
            <span>{t('stray.body', { owner: owner.title })}</span>
            <Button
              variant="outline"
              size="sm"
              className="mt-1"
              disabled={busy}
              onClick={() => {
                onAddDevice(owner, d.mac);
              }}
            >
              {t('stray.add', { owner: owner.title })}
            </Button>
          </AlertDescription>
        </Alert>
      ))}

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
        {clock !== undefined &&
          states.map(({ e, st }) => {
            const mac = st.mac ?? e.macs[0] ?? '';
            const older = blockedByOlder(mac, rules, overrides, clock);
            const safe = e.person?.safeSearch === true ? safeText(status, filtered, filtering) : undefined;
            const opened = open?.key === e.key ? open.which : undefined;
            const words = e.person === undefined ? [] : filteringWords(e.person);
            return (
              <div key={e.key} id={`dc-${e.key}`} className="min-w-0 scroll-mt-20">
                <PersonCard
                  entry={e}
                  st={st}
                  spans={weekSpans(mac, rules)}
                  clock={clock}
                  devices={deviceMap}
                  seen={status?.seen ?? {}}
                  usage={usageOf(e)}
                  me={me}
                  safeSearch={safe}
                  filtering={
                    words.length === 0 ? undefined : filtering ? listText(words) : tx('device-control', 'safe.filteringWaits')
                  }
                  extraOk={
                    e.person === undefined || older
                      ? 'old'
                      : st.state.reason === 'schedule' || st.state.reason === 'always'
                        ? 'yes'
                        : 'no'
                  }
                  morning={atText(morningAfter(e.own?.windows ?? [], clock), clock)}
                  busy={busy}
                  open={opened === 'pause' || opened === 'extra' ? opened : undefined}
                  onOpen={(which) => {
                    setOpen(which === undefined ? undefined : { key: e.key, which });
                  }}
                  onEdit={() => {
                    onEdit(e);
                  }}
                  onPause={(c) => {
                    onPause(e, c);
                  }}
                  onExtra={(c) => {
                    onExtra(e, c, mac);
                  }}
                  onResume={() => {
                    onResume(e);
                  }}
                >
                  {e.person !== undefined && status !== undefined && (
                    <LimitsPart
                      target={e.person.id}
                      name={e.title}
                      status={status}
                      windows={e.own?.windows ?? []}
                      clock={clock}
                      filtering={filtering}
                      filterOn={filtered}
                      busy={busy}
                      open={opened === 'block' || opened === 'allow' ? opened : undefined}
                      onOpen={(which) => {
                        setOpen(which === undefined ? undefined : { key: e.key, which });
                      }}
                      onRun={onRun}
                    />
                  )}
                </PersonCard>
              </div>
            );
          })}
      </div>

      <div className="flex flex-wrap gap-2">
        <Button
          size="lg"
          className="h-11"
          onClick={() => {
            onAdd('person');
          }}
        >
          <PlusIcon /> {t('add.group')}
        </Button>
        <Button
          size="lg"
          variant="outline"
          className="h-11"
          onClick={() => {
            onAdd('device');
          }}
        >
          <PlusIcon /> {t('add.device')}
        </Button>
      </div>
      <OutOfScope />
    </>
  );
}

function safeText(s: DcStatus | undefined, filtered: boolean, filtering: boolean): { on: boolean; text: string } {
  if (filtering || s?.adguard.state === 'active') return { on: true, text: tx('device-control', 'safe.on') };
  if (s?.adguard.enabled === true) return { on: false, text: tx('device-control', 'safe.waiting') };
  if (filtered) return { on: false, text: tx('device-control', 'safe.waitingForMilk') };
  return { on: false, text: tx('device-control', 'safe.needsAdguard') };
}

function ClockAlert({ text }: { text: string }): ReactElement {
  const t = useT('device-control');
  return (
    <Alert variant="warning">
      <ClockAlertIcon />
      <AlertTitle>{t('clock.title')}</AlertTitle>
      <AlertDescription>
        <span>{text}</span>
        <GoLink to={pageLink('time')}>{tx('device-control', 'clock.link')}</GoLink>
      </AlertDescription>
    </Alert>
  );
}

function OutOfScope(): ReactElement {
  const t = useT('device-control');
  return <p className="max-w-prose text-xs text-muted-foreground">{t('outOfScope')}</p>;
}
