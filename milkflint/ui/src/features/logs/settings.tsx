import { tx } from '@/i18n/core';
// What the Logs page's settings decide: what each log records, and what's
// kept after a restart on the router's storage (its flash memory): the logs,
// Network Quality's history, data usage and when devices were first seen,
// each only in memory until it's turned on. The switches that change how
// the router runs (the debug
// log's counters and snapshot, the memory error checker) are on
// Performance tuning, under Diagnostics; they write the same milkflint.logs
// section, so a save here writes them back as they were loaded.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { explain } from '@/components/explain';
import { FormSaveBar, SelectField, SwitchField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { pageLink } from '@/lib/router';
import { logSettingsChanges } from './api';
import { logSettingsSchema } from './model';
import { logsQueries } from './queries';

const sizes = ['1', '3', '10'];
const intervals = ['5', '10', '30', '60'];

// what the Wi-Fi log adds to its device lines, each with its own switch
const wifiParts: { key: 'channel' | 'mu' | 'rrm' | 'net'; option: string; title: string; hint: string }[] = [
  {
    key: 'channel',
    option: 'wifi_channel',
    get title(): string {
      return tx('logs', 'settings.part.channel.title');
    },
    get hint(): string {
      return tx('logs', 'settings.part.channel.hint');
    },
  },
  {
    key: 'mu',
    option: 'wifi_mu',
    get title(): string {
      return tx('logs', 'settings.part.mu.title');
    },
    get hint(): string {
      return tx('logs', 'settings.part.mu.hint');
    },
  },
  {
    key: 'rrm',
    option: 'wifi_rrm',
    get title(): string {
      return tx('logs', 'settings.part.rrm.title');
    },
    get hint(): string {
      return tx('logs', 'settings.part.rrm.hint');
    },
  },
  {
    key: 'net',
    option: 'wifi_net',
    get title(): string {
      return tx('logs', 'settings.part.net.title');
    },
    get hint(): string {
      return tx('logs', 'settings.part.net.hint');
    },
  },
];

const uci = (option: string): string => `milkflint.logs.${option}`;

/** What gets logged: inside a PageBoundary (nothing shows while it loads). */
export function LogSettingsCard(): ReactElement {
  const { data } = useSuspenseQuery(logsQueries.settings());
  const { state, apply } = useApply();
  const settings = useSettingsForm({
    schema: logSettingsSchema,
    saved: data,
    onSave: (values) => apply(logSettingsChanges(values, data)),
  });
  const { form } = settings;
  const values = useFormValues(form);
  const partsOff = wifiParts.filter((p) => !values[p.key]).map((p) => p.title);
  const sizeOptions = [...sizes, ...(sizes.includes(values.size) ? [] : [values.size])].map((v) => ({
    value: v,
    label: `${v} MB`,
  }));
  const intervalOptions = [...intervals, ...(intervals.includes(values.interval) ? [] : [values.interval])].map((v) => ({
    value: v,
    label: tx('logs', 'settings.seconds', { v }),
  }));
  return (
    <>
      <ApplyStatus state={state} />
      <Card>
        <CardHeading title={tx('logs', 'settings.title')} description={tx('logs', 'settings.whatEachLogRecordsAndWhatsKept')} />
        <CardContent>
          <div className="grid gap-x-10 xl:grid-cols-2">
            <div className="flex min-w-0 flex-col">
              <section aria-labelledby="logs-which" className="flex min-w-0 flex-col">
                <h3 id="logs-which" className="border-b pb-2 text-sm font-semibold">
                  {tx('logs', 'settings.which')}
                </h3>
                <div className="divide-y">
                  <form.Field name="wifi">
                    {(field) => (
                      <SwitchField
                        field={field}
                        id="logs-wifi"
                        label={tx('logs', 'kind.wifi.title')}
                        {...explain(tx('logs', 'settings.wifi.hint'), [uci('wifi')])}
                      />
                    )}
                  </form.Field>
                  <form.Field name="radar">
                    {(field) => (
                      <SwitchField
                        field={field}
                        id="logs-radar"
                        label={tx('logs', 'kind.radar.title')}
                        {...explain(tx('logs', 'settings.the5GHzRadarChecksRadarHeard'), [uci('radar')])}
                      />
                    )}
                  </form.Field>
                  <form.Field name="dns">
                    {(field) => (
                      <SwitchField
                        field={field}
                        id="logs-dns"
                        label={tx('logs', 'kind.dns.title')}
                        {...explain(tx('logs', 'settings.dns.hint'), [uci('dns'), 'dhcp.@dnsmasq[0].logqueries'])}
                      />
                    )}
                  </form.Field>
                </div>
              </section>
              <section aria-labelledby="logs-size" className="mt-4 flex min-w-0 flex-col">
                <h3 id="logs-size" className="border-b pb-2 text-sm font-semibold">
                  {tx('logs', 'settings.howBigAndHowOften')}
                </h3>
                <div className="divide-y">
                  <form.Field name="size">
                    {(field) => (
                      <SelectField
                        field={field}
                        id="logs-size"
                        label={tx('logs', 'settings.size.label')}
                        {...explain(tx('logs', 'settings.size.hint'), [uci('size')])}
                        options={sizeOptions}
                        triggerClassName="w-40"
                      />
                    )}
                  </form.Field>
                  <form.Field name="interval">
                    {(field) => (
                      <SelectField
                        field={field}
                        id="logs-interval"
                        label={tx('logs', 'settings.interval.label')}
                        {...explain(tx('logs', 'settings.interval.hint'), [uci('wifi_interval')])}
                        options={intervalOptions}
                        disabled={!values.wifi && !values.counters && !values.snapshot}
                        triggerClassName="w-40"
                      />
                    )}
                  </form.Field>
                </div>
              </section>
            </div>
            <section aria-labelledby="logs-kept" className="flex min-w-0 flex-col max-xl:mt-4">
              <h3 id="logs-kept" className="border-b pb-2 text-sm font-semibold">
                {tx('logs', 'settings.keptAfterARestart')}
              </h3>
              <p className="pt-3 text-sm text-muted-foreground">{tx('logs', 'settings.offEachIsOnlyInMemoryA')}</p>
              <div className="divide-y">
                <form.Field name="persist">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="logs-persist"
                      label={tx('logs', 'page.logs')}
                      status={<span className="text-xs text-warning">{tx('logs', 'settings.writesToTheFlashMemoryAllThe')}</span>}
                      {...explain(tx('logs', 'settings.theSystemLogTheKernelsLinesIncluded'), [uci('persist')])}
                    />
                  )}
                </form.Field>
                <form.Field name="keepNetquality">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="logs-keep-netquality"
                      label={tx('logs', 'settings.networkQualityHistory')}
                      {...explain(tx('logs', 'settings.theMinuteAndQuarterHourFiguresBehind'), [uci('persist_netquality')])}
                    />
                  )}
                </form.Field>
                {data.nlbwmon !== undefined && (
                  <form.Field name="keepUsage">
                    {(field) => (
                      <SwitchField
                        field={field}
                        id="logs-keep-usage"
                        label={tx('logs', 'settings.dataUsage')}
                        {...explain(tx('logs', 'settings.eachDevicesCountsForThisPeriodEtc'), [
                          `nlbwmon.${data.nlbwmon ?? ''}.database_directory`,
                        ])}
                      />
                    )}
                  </form.Field>
                )}
                <form.Field name="keepSeen">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="logs-keep-seen"
                      label={tx('logs', 'settings.whenDevicesWereFirstSeen')}
                      {...explain(tx('logs', 'settings.theFirstSeenDatesOnTheDevice'), [uci('persist_seen')])}
                    />
                  )}
                </form.Field>
              </div>
            </section>
          </div>
          <MoreSettings
            summary={
              !values.wifi
                ? tx('logs', 'settings.more.wifiOff')
                : partsOff.length === 0
                  ? undefined
                  : tx('logs', 'settings.off', { value: partsOff.join(', ') })
            }
          >
            <p className="py-3 text-sm text-muted-foreground">
              {values.wifi ? tx('logs', 'settings.more.adds') : tx('logs', 'settings.more.addsOff')}
            </p>
            <div className="grid gap-x-10 divide-y xl:grid-cols-2 xl:divide-y-0">
              {wifiParts.map((p) => (
                <form.Field key={p.key} name={p.key}>
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`logs-${p.key}`}
                      label={p.title}
                      {...explain(p.hint, [uci(p.option)])}
                      disabled={!values.wifi}
                    />
                  )}
                </form.Field>
              ))}
            </div>
          </MoreSettings>
          <p className="border-t pt-4 text-sm text-muted-foreground">
            {tx('logs', 'settings.theDebugLogsCountersAndSnapshotAnd')}{' '}
            <Link {...pageLink('tuning', 'diagnostics')} className="font-medium link">
              {tx('logs', 'page.performanceTuningUnderDiagnostics')}
            </Link>
            .
          </p>
        </CardContent>
      </Card>
      <FormSaveBar settings={settings} busy={state.phase === 'applying'} />
    </>
  );
}
