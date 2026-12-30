import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Data usage: nlbwmon's count of what each device (or application) has
// downloaded and uploaded this accounting period. It opens on the totals and
// the period, then the devices, busiest first (or sorted by a column): a
// table on a wide screen, a card each on a phone, 50 at a time.
// #/data-statistics/<mac> shows one device (All
// devices links here). Counting can be turned off; while it's off the page
// says so and how to turn it on.
import { ArrowDownIcon, ArrowUpIcon, ChartColumnIcon, PackageXIcon } from 'lucide-react';
import { useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Field } from '@/components/field';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { FormSaveBar } from '@/components/form';
import { PageBoundary } from '@/components/page-boundary';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { useApply } from '@/hooks/use-apply';
import { firstSeenText } from '@/lib/api/seen';
import { Freshness } from '@/components/freshness';
import { DeviceLive } from '@/components/device-live';
import { formatBytes, formatNumber } from '@/lib/format';
import { pageLink, useSubPath } from '@/lib/router';
import { Segmented } from '../firewall/parts';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { explain } from '@/components/explain';
import { DeviceAddresses } from '../clients/addresses';
import { deviceLabel, unnamedDeviceText } from '../clients/model';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { isMac } from '@/lib/schemas';
import { periodStart, type UsageRow } from './api';
import { HistoryCard } from './history-card';
import {
  dataUsageFormSchema,
  macFromPath,
  resetDays,
  routerMacs,
  shownRows,
  toChanges,
  toForm,
  totals,
  type View,
} from './model';
import { dataUsageQueries } from './queries';

function periodLabel(start: string, index: number): string {
  return index === 0
    ? tx('data-statistics', 'page.thisPeriodSince', { value: periodStart(start) })
    : tx('data-statistics', 'page.since', { value: periodStart(start) });
}

/** Download and upload against the busiest row's total, in the chart colours the totals use. */
function ShareBar({ row, top }: { row: UsageRow; top: number }): ReactElement {
  return (
    <div className="flex h-1.5 overflow-hidden rounded-full bg-muted" aria-hidden="true">
      <div className="bg-chart-2" style={{ width: `${String((row.rx / top) * 100)}%` }} />
      <div className="bg-chart-1" style={{ width: `${String((row.tx / top) * 100)}%` }} />
    </div>
  );
}

function Down({ children }: { children: ReactNode }): ReactElement {
  return (
    <span className="inline-flex items-center gap-1 whitespace-nowrap">
      <ArrowDownIcon className="size-3.5 shrink-0 text-chart-2" aria-label={tx('data-statistics', 'list.downloaded')} />
      {children}
    </span>
  );
}

function Up({ children }: { children: ReactNode }): ReactElement {
  return (
    <span className="inline-flex items-center gap-1 whitespace-nowrap">
      <ArrowUpIcon className="size-3.5 shrink-0 text-chart-1" aria-label={tx('data-statistics', 'list.uploaded')} />
      {children}
    </span>
  );
}

const appName = (r: UsageRow): string => (r.key === 'other' || r.key === '' ? tx('data-statistics', 'list.otherApp') : r.key);

/** A device's name (or that it has none) over its IPv4 address and MAC, each with a copy button; or an application's name. */
function Title({ r, view, name }: { r: UsageRow; view: View; name: string | undefined }): ReactElement {
  return view === 'devices' ? (
    <span className="flex min-w-0 flex-col gap-0.5">
      <span className={name === undefined ? 'truncate text-muted-foreground' : 'truncate font-medium'}>{deviceLabel(name)}</span>
      {!isMac(r.key) ? (
        <span className="font-mono text-xs break-all text-muted-foreground">{r.ip ?? r.key}</span>
      ) : (
        <DeviceAddresses name={name} ip={r.ip} mac={r.key.toLowerCase()} />
      )}
    </span>
  ) : (
    <span className="truncate font-medium">{appName(r)}</span>
  );
}

/** The columns: the name (an unnamed device last) and each figure sort; the share is against the busiest row's total. */
function usageColumns(view: View, names: Map<string, string>, top: number): Column<UsageRow>[] {
  const name = (r: UsageRow): string | undefined => names.get(r.key.toLowerCase());
  return [
    {
      label: view === 'devices' ? tx('data-statistics', 'list.column.device') : tx('data-statistics', 'list.column.application'),
      cell: (r) => <Title r={r} view={view} name={name(r)} />,
      sort: view === 'devices' ? name : appName,
      sortLabel: tx('data-statistics', 'page.byName'),
      className: 'w-1/3 max-w-0',
    },
    {
      label: tx('data-statistics', 'list.column.download'),
      cell: (r) => formatBytes(r.rx),
      sort: (r) => r.rx,
      sortDescFirst: true,
      sortLabel: tx('data-statistics', 'page.mostDownloadedFirst'),
      className: 'text-right tabular',
    },
    {
      label: tx('data-statistics', 'list.column.upload'),
      cell: (r) => formatBytes(r.tx),
      sort: (r) => r.tx,
      sortDescFirst: true,
      sortLabel: tx('data-statistics', 'page.mostUploadedFirst'),
      className: 'text-right tabular',
    },
    { label: tx('data-statistics', 'list.column.share'), cell: (r) => <ShareBar row={r} top={top} />, className: 'w-1/4' },
    {
      label: tx('data-statistics', 'list.column.connections'),
      cell: (r) => formatNumber(r.conns),
      sort: (r) => r.conns,
      sortDescFirst: true,
      sortLabel: tx('data-statistics', 'page.mostConnectionsFirst'),
      className: 'text-right text-muted-foreground tabular',
    },
  ];
}

/** The rows, busiest first: a table on a wide screen, a card each on a phone, 50 at a time. */
function UsageList({
  rows,
  view,
  names,
  empty,
}: {
  rows: readonly UsageRow[];
  view: View;
  names: Map<string, string>;
  empty: string;
}): ReactElement {
  const top = Math.max(1, ...rows.map((r) => r.rx + r.tx));
  const columns = useMemo(() => usageColumns(view, names, top), [view, names, top]);
  return (
    <DataTable
      // devices and applications sort apart
      key={view}
      label={
        view === 'devices'
          ? tx('data-statistics', 'page.dataUsageByDevice')
          : tx('data-statistics', 'page.dataUsageByApplication')
      }
      columns={columns}
      rows={rows}
      rowKey={(r) => r.key}
      empty={empty}
      defaultOrder={tx('data-statistics', 'defaultOrder.BusiestFirst')}
      pageSize={50}
      framed={false}
      inset
      wide="md"
      card={(r) => (
        <div className="flex flex-col gap-2 px-4 py-3">
          <span className="flex items-start justify-between gap-3">
            <Title r={r} view={view} name={names.get(r.key.toLowerCase())} />
            <span className="flex shrink-0 flex-col items-end gap-0.5 text-sm tabular">
              <Down>{formatBytes(r.rx)}</Down>
              <span className="text-muted-foreground">
                <Up>{formatBytes(r.tx)}</Up>
              </span>
            </span>
          </span>
          <ShareBar row={r} top={top} />
          <span className="text-xs text-muted-foreground tabular">
            {formatNumber(r.conns)} {tx('data-statistics', 'page.connectionWord', { count: r.conns })}
          </span>
        </div>
      )}
    />
  );
}

const resetText = (day: string): string =>
  day === 'custom' ? tx('data-statistics', 'reset.custom') : tx('data-statistics', 'reset.day', { day });

/** The totals for what's shown, and the period they cover (an earlier one can be picked). */
function UsageAnswer({
  sum,
  whose,
  periods,
  current,
  resetDay,
  onPeriod,
}: {
  sum: { rx: number; tx: number };
  whose: string;
  periods: readonly string[];
  current: string | undefined;
  resetDay: string | undefined;
  onPeriod: (start: string) => void;
}): ReactElement {
  return (
    <Answer columns={3}>
      <AnswerCell
        title={tx('data-statistics', 'list.downloaded')}
        value={
          <>
            <ArrowDownIcon className="size-4 shrink-0 text-chart-2" aria-hidden="true" />
            <Figure>{formatBytes(sum.rx)}</Figure>
          </>
        }
      >
        {whose}
      </AnswerCell>
      <AnswerCell
        title={tx('data-statistics', 'list.uploaded')}
        value={
          <>
            <ArrowUpIcon className="size-4 shrink-0 text-chart-1" aria-hidden="true" />
            <Figure>{formatBytes(sum.tx)}</Figure>
          </>
        }
      >
        {whose}
      </AnswerCell>
      <AnswerCell
        title={tx('data-statistics', 'answer.period.title')}
        value={
          <Figure>
            {current === undefined
              ? tx('data-statistics', 'answer.period.this')
              : tx('data-statistics', 'page.since', { value: periodStart(current) })}
          </Figure>
        }
        action={
          periods.length > 1 && (
            <Select value={current ?? ''} onValueChange={onPeriod}>
              <SelectTrigger className="h-8 w-full sm:w-64" aria-label={tx('data-statistics', 'answer.period.title')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {periods.map((p, i) => (
                  <SelectItem key={p} value={p}>
                    {periodLabel(p, i)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )
        }
      >
        {resetDay === undefined ? undefined : resetText(resetDay)}
      </AnswerCell>
    </Answer>
  );
}

export function DataStatisticsPage(): ReactElement {
  return (
    <>
      <PageHeader title={tx('data-statistics', 'header.title')} description={tx('data-statistics', 'header.description')} />
      <PageBoundary>
        <DataUsage />
      </PageBoundary>
    </>
  );
}

function DataUsage(): ReactElement {
  const { data: saved } = useSuspenseQuery(dataUsageQueries.settings());
  const periods = useLive(dataUsageQueries.periods());
  const names = useLive(dataUsageQueries.names()).data ?? new Map<string, string>();
  const routerIps = useLive(dataUsageQueries.routerIps()).data;
  const [period, setPeriod] = useState('');
  const [view, setView] = useState<View>('devices');
  const usage = useLive(dataUsageQueries.usage(period, view === 'devices' ? 'mac' : 'layer7'));
  const sub = useSubPath();
  // turned on or off: what's counted changes too, and a save refreshes every read
  const { state, apply } = useApply();
  const settings = useSettingsForm({
    schema: dataUsageFormSchema,
    saved: toForm(saved),
    onSave: (values) => apply(toChanges(values, saved)),
  });
  const { form } = settings;
  const values = useFormValues(form);

  const one = view === 'devices' ? macFromPath(sub) : undefined;
  // when the router first saw the one device, read once the page opens
  const seen = useQuery(dataUsageQueries.seen()).data;
  const firstSeen = one === undefined || seen === undefined ? undefined : firstSeenText(seen, one);
  const rows = shownRows(usage.data ?? [], view, routerIps, one);
  const sum = totals(rows);
  const hide = routerMacs(usage.data ?? [], routerIps);
  const list = periods.data?.periods ?? [];
  const current = period === '' ? list[0] : period;
  const oneGiven = one === undefined ? undefined : names.get(one);
  // (not deviceLabel(): React's compiler takes a call on `names` for a change to it)
  const oneName = one === undefined ? undefined : (oneGiven ?? unnamedDeviceText());
  // an unnamed device's MAC, beside "Unnamed device"
  const oneMac = oneGiven === undefined ? one : undefined;
  const whose = `${oneName ?? (view === 'devices' ? tx('data-statistics', 'page.yourDevices') : tx('data-statistics', 'page.everythingCounted'))}, ${period === '' ? tx('data-statistics', 'page.thisPeriod') : tx('data-statistics', 'page.thatPeriod')}.`;
  const installed = periods.data?.installed !== false;
  const off = periods.data?.enabled === false;

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {!installed ? (
          <Card className="px-5 py-5">
            <Note tone="warning" icon={<PackageXIcon />} title={tx('data-statistics', 'missing.title')}>
              <p>{tx('data-statistics', 'missing.text')}</p>
              <GoLink to={pageLink('upgrade')} className="mt-2">
                {tx('data-statistics', 'missing.upgrade')}
              </GoLink>
            </Note>
          </Card>
        ) : off ? (
          <Card className="px-5 py-5">
            <Note tone="info" icon={<ChartColumnIcon />} title={tx('data-statistics', 'off.title')}>
              <p>
                {tx('data-statistics', 'off.text')}
                {saved.history && tx('data-statistics', 'page.the24HourHistoryIsDeleted')}
              </p>
              {saved.toggle && !values.enabled && (
                <Button
                  size="sm"
                  className="mt-3"
                  onClick={() => {
                    form.setFieldValue('enabled', true);
                  }}
                >
                  {tx('data-statistics', 'off.turnOn')}
                </Button>
              )}
            </Note>
          </Card>
        ) : usage.error !== undefined && usage.data === undefined ? (
          <LoadError error={usage.error} retry={usage.refresh} />
        ) : usage.data === undefined ? (
          <FormSkeleton />
        ) : (
          <>
            <UsageAnswer
              sum={sum}
              whose={whose}
              periods={list}
              current={current}
              resetDay={saved.day}
              onPeriod={(p) => {
                setPeriod(p === list[0] ? '' : p);
              }}
            />
            <Card className="gap-0 pb-0">
              <CardHeading
                title={
                  view === 'devices' ? tx('data-statistics', 'usage.title.devices') : tx('data-statistics', 'usage.title.apps')
                }
                description={tx('data-statistics', 'page.busiestFirstCountedFromTheRoutersConnection')}
                status={<Freshness at={usage.at} next={usage.next} />}
                action={
                  <Segmented<View>
                    label={tx('data-statistics', 'usage.groupBy')}
                    value={view}
                    options={[
                      { value: 'devices', label: tx('data-statistics', 'usage.groupBy.devices') },
                      { value: 'apps', label: tx('data-statistics', 'usage.groupBy.apps') },
                    ]}
                    onChange={setView}
                  />
                }
              />
              {oneName !== undefined && (
                <div className="mt-4 flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-t bg-muted/60 px-5 py-2 text-sm">
                  <span>
                    {tx('data-statistics', 'page.only')} <span className="font-medium">{oneName}</span>
                    {oneMac !== undefined && <span className="ml-2 font-mono text-xs text-muted-foreground">{oneMac}</span>}
                    {firstSeen !== undefined && <span className="block text-xs text-muted-foreground">{firstSeen}</span>}
                  </span>
                  <GoLink to={pageLink('data-statistics')}>{tx('data-statistics', 'usage.everyDevice')}</GoLink>
                </div>
              )}
              {one !== undefined && (
                <div className="px-5">
                  <DeviceLive mac={one} />
                </div>
              )}
              <div className="mt-4">
                <UsageList
                  rows={rows}
                  view={view}
                  names={names}
                  empty={
                    one === undefined ? tx('data-statistics', 'usage.empty.all') : tx('data-statistics', 'usage.empty.device')
                  }
                />
              </div>
            </Card>
            {view === 'devices' && <HistoryCard on={saved.history} mac={one} names={names} hide={hide} />}
          </>
        )}
        {installed && (saved.toggle || saved.section !== undefined) && (
          <Card>
            <CardHeading
              title={tx('data-statistics', 'counting.title')}
              description={tx('data-statistics', 'counting.description')}
            />
            <CardContent className="divide-y">
              {saved.toggle && (
                <Field
                  id="ds-on"
                  label={tx('data-statistics', 'counting.enabled.label')}
                  {...explain(
                    tx('data-statistics', 'page.countsWhatEachDeviceDownloadsAndUploads', {
                      value: saved.history ? tx('data-statistics', 'page.the24HourHistoryIsDeleted') : '',
                    }),
                    ['milkflint.datastats.enabled'],
                    <p>{tx('data-statistics', 'page.theCountingIsNlbwmonReadingTheRouters')}</p>,
                  )}
                >
                  <form.Field name="enabled">
                    {(field) => (
                      <Switch
                        id="ds-on"
                        checked={field.state.value}
                        onCheckedChange={(v) => {
                          field.handleChange(v);
                        }}
                      />
                    )}
                  </form.Field>
                </Field>
              )}
              {saved.toggle && (
                <Field
                  id="ds-history"
                  label={tx('data-statistics', 'page.keepA24HourHistoryPerDevice')}
                  status={!values.enabled ? tx('data-statistics', 'page.needsDataUsageCountingToBeOn') : undefined}
                  {...explain(tx('data-statistics', 'page.addsTheLast148And'), ['milkflint.datastats.history'])}
                >
                  <form.Field name="history">
                    {(field) => (
                      <Switch
                        id="ds-history"
                        checked={field.state.value && values.enabled}
                        disabled={!values.enabled}
                        onCheckedChange={(v) => {
                          field.handleChange(v);
                        }}
                      />
                    )}
                  </form.Field>
                </Field>
              )}
              {saved.section !== undefined && (
                <Field
                  id="ds-day"
                  label={tx('data-statistics', 'counting.day.label')}
                  {...explain(tx('data-statistics', 'counting.day.explain'), [`nlbwmon.${saved.section}.database_interval`])}
                >
                  <form.Field name="day">
                    {(field) => (
                      <Select
                        value={field.state.value}
                        onValueChange={(v) => {
                          field.handleChange(v);
                        }}
                      >
                        <SelectTrigger id="ds-day">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent className="max-h-72">
                          {resetDays.map((d) => (
                            <SelectItem key={d} value={d}>
                              <T ns="data-statistics" k="page.dayOfEachMonth" values={{ d }} />
                            </SelectItem>
                          ))}
                          {saved.day === 'custom' && (
                            <SelectItem value="custom">{tx('data-statistics', 'counting.day.custom')}</SelectItem>
                          )}
                        </SelectContent>
                      </Select>
                    )}
                  </form.Field>
                </Field>
              )}
            </CardContent>
          </Card>
        )}
      </div>
      <FormSaveBar settings={settings} busy={state.phase === 'applying'} />
    </>
  );
}
