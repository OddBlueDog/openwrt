import { tx, useT } from '@/i18n';
// The Network quality page: the probe's live answer first (the score, the
// internet ping, its jitter and loss, each probe's typical time), then the
// latency and route charts with their tables, loss strip and CSV, then what
// to measure. Its on/off sits in the page header, as on Smart Queue.
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, type ReactNode, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { FormSaveBar, SelectField, SwitchField, TextField } from '@/components/form';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { formatNumber } from '@/lib/format';
import { PowerSwitch } from '@/components/power-switch';
import { QualityNow, QualityOff } from './answer';
import { type Bucket, getHistory, type History, type Route, type Sample } from './api';
import { pingTargets, type QualityForm, qualityFormSchema, toChanges } from './model';
import { qualityQueries } from './queries';
import { type ChartLine, csvName, historyLine, type LineSpec, linesToCsv, liveLine } from './chart-data';
import { type DnsLine, dnsLines } from './dns-lines';
import { ms } from './format';
import { LatencyChart } from './latency-chart';
import { type Live, useLive as useLiveQuality, WINDOW_SECONDS } from './live';
import { summarize } from './score';

const routeColors = ['var(--chart-1)', 'var(--chart-2)', 'var(--chart-3)', 'var(--chart-4)'];
// the DNS servers asked now: the theme's series 2, 4, 5 and 6 (the probe
// asks four at most); the line from before the probe asked each, muted
const dnsColors = ['var(--chart-2)', 'var(--chart-4)', 'var(--chart-5)', 'var(--chart-6)'];
const dnsColor = (l: DnsLine, order: readonly string[]): string =>
  l.current ? (dnsColors[order.indexOf(l.key)] ?? 'var(--chart-2)') : 'var(--muted-foreground)';

// The charts' time span: the last hour from the live samples, or the
// probe's minute history merged into `step`-second buckets. `csvStep` is
// the CSV's: finer than the chart where the router can read it quickly.
// `text` names its texts: span.<text>.label on the picker, .short in a line.
const spans = [
  { key: '1h', text: 'hour', seconds: 3600, step: undefined, csvStep: undefined },
  { key: '24h', text: 'day', seconds: 86400, step: 120, csvStep: 60 },
  { key: '7d', text: 'week', seconds: 7 * 86400, step: 900, csvStep: 900 },
] as const;
type Span = (typeof spans)[number];

const spanShort = (span: Span): string => tx('network-quality', `span.${span.text}.short`);

function SpanPicker({ span, onChange }: { span: Span; onChange: (s: Span) => void }): ReactElement {
  const t = useT('network-quality');
  return (
    <div role="group" aria-label={t('span.picker')} className="inline-flex w-fit gap-0.5 rounded-md border p-0.5">
      {spans.map((s) => (
        <Button
          key={s.key}
          type="button"
          size="sm"
          variant={span.key === s.key ? 'secondary' : 'ghost'}
          className="h-7 px-3"
          aria-pressed={span.key === s.key}
          onClick={() => {
            onChange(s);
          }}
        >
          {t(`span.${s.text}.label`)}
        </Button>
      ))}
    </div>
  );
}

/** What the lines are read from. */
type Source = { samples: readonly Sample[]; history?: undefined } | { samples?: undefined; history: History };

const toLines = (specs: readonly LineSpec[], source: Source): ChartLine[] =>
  specs.map((spec) => (source.history === undefined ? liveLine(spec, source.samples) : historyLine(spec, source.history)));

/** The latency chart's lines: internet, each DNS server, the gateway (unless it has never answered). */
function latencyLines(source: Source, dnsOrder: readonly string[], gatewayAnswers: boolean | null | undefined): ChartLine[] {
  const dns =
    source.history === undefined
      ? dnsLines(
          source.samples,
          (s) => s.dns_servers,
          (s) => s.dns,
          dnsOrder,
        )
      : dnsLines(
          source.history.buckets,
          (b) =>
            b.dns_servers === undefined
              ? undefined
              : Object.fromEntries(Object.entries(b.dns_servers).map(([k, v]) => [k, v?.[0] ?? null])),
          (b) => b.dns?.[0],
          dnsOrder,
        );
  const dnsSpec = (l: DnsLine): LineSpec => ({
    key: `dns:${l.key}`,
    label: l.key === '' ? l.label : tx('network-quality', 'dns.named', { name: l.label }),
    color: dnsColor(l, dnsOrder),
    // the line from before the probe asked each server reads the single value
    sample: (s) => (l.key === '' ? (s.dns_servers === undefined ? s.dns : undefined) : s.dns_servers?.[l.key]),
    bucket: (b: Bucket) => (l.key === '' ? (b.dns_servers === undefined ? b.dns : undefined) : b.dns_servers?.[l.key]),
  });
  const lines = toLines(
    [
      {
        key: 'internet',
        label: tx('network-quality', 'line.internet'),
        color: 'var(--chart-1)',
        sample: (s) => s.internet,
        bucket: (b) => b.internet,
      },
      ...dns.map(dnsSpec),
      {
        key: 'gateway',
        label: tx('network-quality', 'line.gateway'),
        color: 'var(--chart-3)',
        countLoss: gatewayAnswers !== false,
        sample: (s) => s.gateway,
        bucket: (b) => b.gateway,
      },
    ],
    source,
  );
  return lines.filter((l) => l.key !== 'gateway' || l.points.some((p) => p.v !== undefined));
}

/** A route's name: the probe's three by their key, any other as the router names it. */
function routeLabel(r: Route): string {
  switch (r.key) {
    case 'uk':
      return tx('network-quality', 'route.uk');
    case 'eu':
      return tx('network-quality', 'route.eu');
    case 'us':
      return tx('network-quality', 'route.us');
    default:
      return r.label;
  }
}

const routeLines = (routes: readonly Route[], source: Source): ChartLine[] =>
  toLines(
    routes.map((r, i) => ({
      key: r.key,
      label: routeLabel(r),
      detail: r.host,
      color: routeColors[i % routeColors.length] ?? 'var(--chart-1)',
      // none in a sample between the route rounds, or while the server's address isn't known: not asked
      sample: (s) => s.routes?.[r.key],
      bucket: (b) => b.routes?.[r.key],
    })),
    source,
  );

/** What the charts show for the chosen span. */
interface ChartData {
  start: number;
  end: number;
  spanLabel: string;
  /** The Latency card's description: how often a point is. */
  description: string;
  source?: Source | undefined;
  /** Shown instead of the charts, e.g. while history loads. */
  note?: string | undefined;
}

function liveChart(samples: readonly Sample[], interval: number, now: number): ChartData {
  return {
    start: now - 3600,
    end: now,
    spanLabel: spanShort(spans[0]),
    description: tx('network-quality', 'chart.live.description', { interval }),
    source: { samples },
  };
}

function historyChart(span: Span, history: History | undefined, loading: boolean, now: number, interval: number): ChartData {
  const step = (span.step ?? 60) / 60;
  const description = tx('network-quality', 'chart.history.description', { interval, step });
  if (history === undefined) {
    return {
      start: now - span.seconds,
      end: now,
      spanLabel: spanShort(span),
      description,
      note: loading ? tx('network-quality', 'history.loading') : tx('network-quality', 'history.unavailable'),
    };
  }
  return {
    start: history.start,
    end: history.now,
    spanLabel: spanShort(span),
    description,
    source: { history },
    note:
      history.days === 0
        ? tx('network-quality', 'history.off')
        : history.buckets.length === 0
          ? history.step % 900 === 0
            ? tx('network-quality', 'history.empty15')
            : tx('network-quality', 'history.emptyMinute')
          : undefined,
  };
}

function ChartNote({ children }: { children: ReactNode }): ReactElement {
  return <div className="flex h-52 items-center justify-center text-sm text-muted-foreground">{children}</div>;
}

/** The chart's axis labels: whole numbers, in seconds from 10 s so a long stall's scale stays short. */
const axisMs = (v: number): string =>
  v >= 10_000
    ? tx('network-quality', 'unit.s', { value: formatNumber(v / 1000) })
    : tx('network-quality', 'unit.ms', { value: formatNumber(v) });

/** The UK, Europe and US servers: whether a slowdown is the line or a route abroad. */
function Routes({
  routes,
  chart,
  picker,
  csv,
}: {
  routes: readonly Route[];
  chart: ChartData;
  picker: ReactNode;
  csv: () => Promise<{ name: string; text: string }>;
}): ReactElement {
  const t = useT('network-quality');
  return (
    <Card>
      <CardHeading
        title={t('routes.title')}
        description={t('routes.description')}
        action={<div className="hidden sm:block">{picker}</div>}
      />
      <CardContent>
        <div className="pb-3 sm:hidden">{picker}</div>
        <p className="pb-3 text-xs text-muted-foreground">{t('routes.explain')}</p>
        {chart.note !== undefined || chart.source === undefined ? (
          <ChartNote>{chart.note}</ChartNote>
        ) : (
          <LatencyChart
            label={t('routes.chart')}
            lines={routeLines(routes, chart.source)}
            start={chart.start}
            end={chart.end}
            spanLabel={chart.spanLabel}
            format={axisMs}
            hoverFormat={ms}
            csv={csv}
          />
        )}
      </CardContent>
    </Card>
  );
}

function Results({ live }: { live: Live }): ReactElement {
  const t = useT('network-quality');
  const { status, samples } = live;
  const recent = samples.filter((s) => s.t > status.now - WINDOW_SECONDS);
  const summary = summarize(recent, status.gateway_answers);
  const targets = status.targets;
  const interval = status.interval ?? 5;
  const [span, setSpan] = useState<Span>(spans[0]);
  const history = useLive({
    ...qualityQueries.history(span.seconds, span.step ?? 0),
    enabled: span.step !== undefined,
  });
  const dnsOrder = (targets?.dns_servers ?? []).map((d) => d.key);
  const chart =
    span.step === undefined
      ? liveChart(samples, interval, status.now)
      : historyChart(span, history.data, history.loading, status.now, interval);
  const routes = targets?.routes ?? [];
  const gatewayAnswers = status.gateway_answers;
  // the CSV's data: as charted for the hour and the 7 days, by the minute for the 24 hours
  const csvSource = async (): Promise<Source> => {
    if (span.step === undefined) return { samples };
    if (span.csvStep === span.step && history.data !== undefined) return { history: history.data };
    return { history: await getHistory(span.seconds, span.csvStep) };
  };
  const latencyCsv = async (): Promise<{ name: string; text: string }> => ({
    name: csvName('latency', span.key, status.now),
    text: linesToCsv(latencyLines(await csvSource(), dnsOrder, gatewayAnswers)),
  });
  const routesCsv = async (): Promise<{ name: string; text: string }> => ({
    name: csvName('routes', span.key, status.now),
    text: linesToCsv(routeLines(routes, await csvSource())),
  });
  const picker = <SpanPicker span={span} onChange={setSpan} />;

  return (
    <div className="flex flex-col gap-4">
      <QualityNow status={status} samples={samples} recent={recent} summary={summary} />
      {samples.length > 0 && (
        <>
          <Card>
            <CardHeading
              title={t('latency.title')}
              description={chart.description}
              action={<div className="hidden sm:block">{picker}</div>}
            />
            <CardContent>
              <div className="pb-3 sm:hidden">{picker}</div>
              {chart.note !== undefined || chart.source === undefined ? (
                <ChartNote>{chart.note}</ChartNote>
              ) : (
                <LatencyChart
                  label={t('latency.chart')}
                  lines={latencyLines(chart.source, dnsOrder, gatewayAnswers)}
                  start={chart.start}
                  end={chart.end}
                  spanLabel={chart.spanLabel}
                  format={axisMs}
                  hoverFormat={ms}
                  csv={latencyCsv}
                />
              )}
            </CardContent>
          </Card>
          {routes.length > 0 && <Routes routes={routes} chart={chart} picker={picker} csv={routesCsv} />}
        </>
      )}
    </div>
  );
}

// ---- settings -------------------------------------------------------------

export function NetworkQualityPage(): ReactElement {
  const live = useLiveQuality(2000);
  const settings = useQuery(qualityQueries.settings());
  const results =
    live.data === undefined ? (
      live.error === undefined ? (
        <FormSkeleton />
      ) : (
        <LoadError error={live.error} retry={live.refresh} />
      )
    ) : live.data.status.enabled ? (
      <Results live={live.data} />
    ) : (
      <QualityOff />
    );
  if (settings.data === undefined) {
    return (
      <QualityLayout
        results={results}
        settings={settings.error === null ? null : <LoadError error={settings.error} retry={() => void settings.refetch()} />}
      />
    );
  }
  return <QualityWithSettings saved={settings.data} results={results} />;
}

/** The page: its header (with the on/off once the settings are read), the results, the settings, the save bar. */
function QualityLayout({
  power,
  results,
  status,
  settings,
  saveBar,
}: {
  power?: ReactNode;
  results: ReactNode;
  status?: ReactNode;
  settings: ReactNode;
  saveBar?: ReactNode;
}): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('network-quality', 'page.networkQuality')}
        description={tx('network-quality', 'page.latencyToYourGatewayTheInternetAnd')}
        actions={power}
      />
      <div className="flex flex-col gap-4">
        {status}
        {results}
        {settings}
      </div>
      {saveBar}
    </>
  );
}

function QualityWithSettings({ saved, results }: { saved: QualityForm; results: ReactNode }): ReactElement {
  const { state, apply } = useApply();
  const settings = useSettingsForm({
    schema: qualityFormSchema,
    saved,
    onSave: (values) => apply(toChanges(values, saved)),
  });
  const { form } = settings;
  const values = useFormValues(form);
  const intervals = ['2', '5', '10', '30'];

  return (
    <QualityLayout
      power={
        <PowerSwitch
          name="Network quality"
          on={values.enabled}
          saved={saved.enabled}
          onChange={(v) => {
            form.setFieldValue('enabled', v);
          }}
        />
      }
      status={<ApplyStatus state={state} />}
      results={results}
      settings={
        <Card>
          <CardHeading
            title={tx('network-quality', 'settings.title')}
            description={tx('network-quality', 'settings.description')}
          />
          <CardContent className="divide-y">
            <form.Field name="pingTarget">
              {(field) => (
                <SelectField
                  field={field}
                  id="nq-target"
                  label={tx('network-quality', 'target.label')}
                  hint={tx('network-quality', 'target.hint')}
                  why={tx('network-quality', 'page.why')}
                  options={[
                    ...pingTargets.map((p) => ({ value: p.value, label: p.label })),
                    { value: 'custom', label: tx('network-quality', 'target.custom') },
                  ]}
                />
              )}
            </form.Field>
            {values.pingTarget === 'custom' && (
              <form.Field name="customTarget">
                {(field) => (
                  <TextField
                    field={field}
                    id="nq-custom"
                    label={tx('network-quality', 'custom.label')}
                    className="font-mono"
                    trim
                  />
                )}
              </form.Field>
            )}
            <form.Field name="dnsDomain">
              {(field) => (
                <TextField
                  field={field}
                  id="nq-dns"
                  label={tx('network-quality', 'dnsDomain.label')}
                  hint={tx('network-quality', 'dnsDomain.hint')}
                  why={tx('network-quality', 'page.why.TheDnsPageSServers')}
                  className="font-mono"
                  trim
                />
              )}
            </form.Field>
            <form.Field name="dnsServer">
              {(field) => (
                <TextField
                  field={field}
                  id="nq-dns-server"
                  label={tx('network-quality', 'dnsServer.label')}
                  hint={tx('network-quality', 'dnsServer.hint')}
                  why={tx('network-quality', 'page.why.ForASetupTheRouter')}
                  className="font-mono"
                  placeholder={tx('network-quality', 'dnsServer.placeholder')}
                  trim
                />
              )}
            </form.Field>
            <form.Field name="interval">
              {(field) => (
                <SelectField
                  field={field}
                  id="nq-interval"
                  label={tx('network-quality', 'interval.label')}
                  hint={tx('network-quality', 'interval.hint')}
                  why={tx('network-quality', 'page.why.SavedAsMilkflintNetqualityInterval')}
                  options={[
                    ...intervals.map((s) => ({ value: s, label: tx('network-quality', 'page.seconds', { s }) })),
                    ...(intervals.includes(values.interval)
                      ? []
                      : [
                          {
                            value: values.interval,
                            label: tx('network-quality', 'page.seconds2', { interval: values.interval }),
                          },
                        ]),
                  ]}
                />
              )}
            </form.Field>
            <form.Field name="routes">
              {(field) => (
                <SwitchField
                  field={field}
                  id="nq-routes"
                  label={tx('network-quality', 'routesSetting.label')}
                  hint={tx('network-quality', 'routesSetting.hint')}
                  why={tx('network-quality', 'page.why.VultrSMadeForLatency')}
                />
              )}
            </form.Field>
          </CardContent>
        </Card>
      }
      saveBar={<FormSaveBar settings={settings} busy={state.phase === 'applying'} />}
    />
  );
}
