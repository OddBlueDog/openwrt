import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The Logs page: one log at a time under its tab, newest at the bottom and
// followed live every 5 s, with a filter, the number of lines and a
// download; then what gets logged. The switches that change how the router
// runs (debug counters and snapshot, the memory error checker) are on
// Performance tuning, under Diagnostics.
import { Link, useNavigate } from '@tanstack/react-router';
import {
  BugOffIcon,
  DownloadIcon,
  EyeIcon,
  EyeOffIcon,
  PauseIcon,
  PlayIcon,
  SatelliteDishIcon,
  SearchIcon,
  ServerOffIcon,
  ShieldCheckIcon,
  ShieldOffIcon,
  WifiOffIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { Note } from '@/components/note';
import { PageHeader } from '@/components/layout/page-header';
import { LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { useLive } from '@/lib/query/use-live';
import { PageBoundary } from '@/components/page-boundary';
import { formatBytes } from '@/lib/format';
import { pageLink, type PageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { LogKind, LogStatus } from './api';
import { severity } from './lines';
import { logsQueries } from './queries';
import { LogSettingsCard } from './settings';

const kinds: { id: LogKind; label: string; title: string }[] = [
  {
    id: 'system',
    get label(): string {
      return tx('logs', 'kind.system.label');
    },
    get title(): string {
      return tx('logs', 'kind.system.title');
    },
  },
  {
    id: 'kernel',
    get label(): string {
      return tx('logs', 'kind.kernel.label');
    },
    get title(): string {
      return tx('logs', 'kind.kernel.title');
    },
  },
  {
    id: 'wifi',
    label: 'Wi-Fi',
    get title(): string {
      return tx('logs', 'kind.wifi.title');
    },
  },
  {
    id: 'radar',
    get label(): string {
      return tx('logs', 'kind.radar.label');
    },
    get title(): string {
      return tx('logs', 'kind.radar.title');
    },
  },
  {
    id: 'debug',
    get label(): string {
      return tx('logs', 'kind.debug.label');
    },
    get title(): string {
      return tx('logs', 'kind.debug.title');
    },
  },
  {
    id: 'dns',
    label: 'DNS',
    get title(): string {
      return tx('logs', 'kind.dns.title');
    },
  },
  {
    id: 'banip',
    label: 'banIP',
    get title(): string {
      return tx('logs', 'kind.banip.title');
    },
  },
  {
    id: 'crash',
    get label(): string {
      return tx('logs', 'kind.crash.label');
    },
    get title(): string {
      return tx('logs', 'kind.crash.title');
    },
  },
];

const placeholders: Record<LogKind, string> = {
  get system(): string {
    return tx('logs', 'kind.system.filter');
  },
  get kernel(): string {
    return tx('logs', 'kind.system.filter');
  },
  get wifi(): string {
    return tx('logs', 'kind.wifi.filter');
  },
  get radar(): string {
    return tx('logs', 'kind.radar.filter');
  },
  get debug(): string {
    return tx('logs', 'kind.debug.filter');
  },
  get dns(): string {
    return tx('logs', 'kind.dns.filter');
  },
  get banip(): string {
    return tx('logs', 'kind.banip.filter');
  },
  get crash(): string {
    return tx('logs', 'kind.crash.filter');
  },
};

const DIAGNOSTICS = pageLink('tuning', 'diagnostics');

function debugOn(status: LogStatus | undefined): boolean {
  return status?.counters === true || status?.snapshot === true;
}

// whether the router's own logs are read from a saved one: with them kept, there's none before the first line is saved
function fromSaved(status: LogStatus): boolean {
  return status.system_bytes !== null;
}

// whether banIP's lines may be in the log shown: what it blocked isn't in the saved kernel log
function hasBanip(kind: LogKind, status: LogStatus | undefined): boolean {
  return status?.banip === true && (kind === 'system' || (kind === 'kernel' && !fromSaved(status)));
}

// where the log shown comes from, for the line above it
function source(kind: LogKind, status: LogStatus | undefined): string {
  if (status === undefined) return '';
  if (kind === 'wifi' && !status.wifi) return tx('logs', 'source.off');
  if (kind === 'debug' && !debugOn(status)) return tx('logs', 'source.off');
  if (kind === 'dns' && status.dns !== true) return tx('logs', 'source.off');
  if (kind === 'radar') {
    if (status.radar === false) return tx('logs', 'source.off');
    if (!status.persist) return tx('logs', 'source.since');
    const bytes = status.radar_bytes ?? null;
    return tx('logs', 'page.keptAcrossRestarts', {
      value: bytes === null ? '' : tx('logs', 'page.saved', { value: formatBytes(bytes) }),
    });
  }
  if (kind === 'banip')
    return tx('logs', 'page.banIPsRunsWhatItBlockedIsOn', {
      value: fromSaved(status) ? tx('logs', 'page.keptAcrossRestarts2') : tx('logs', 'page.sinceTheLastRestart'),
    });
  if (kind === 'crash') {
    if (status.kfence_active === false) return tx('logs', 'source.crashNoChecker');
    return tx('logs', 'page.crashesKeptUntilTheRouterLosesPower', {
      value: fromSaved(status) ? tx('logs', 'page.withTheSavedLogs') : tx('logs', 'source.since'),
    });
  }
  const bytes =
    kind === 'wifi'
      ? status.wifi_bytes
      : kind === 'debug'
        ? (status.debug_bytes ?? null)
        : kind === 'dns'
          ? (status.dns_bytes ?? null)
          : status.system_bytes;
  if (kind === 'system' || kind === 'kernel' ? fromSaved(status) : status.persist)
    return tx('logs', 'page.keptAcrossRestarts', {
      value: bytes === null ? '' : tx('logs', 'page.saved', { value: formatBytes(bytes) }),
    });
  return tx('logs', 'source.since');
}

function PageLinkText({ to, children }: { to: PageLink; children: ReactNode }): ReactElement {
  return (
    <Link {...to} className="font-medium link">
      {children}
    </Link>
  );
}

/** Why the log shown is quiet, and where to turn it on. */
function OffNote({ kind, status, empty }: { kind: LogKind; status: LogStatus | undefined; empty: boolean }): ReactElement | null {
  if (kind === 'wifi' && status?.wifi === false) {
    return (
      <Note tone="info" icon={<WifiOffIcon />} title={tx('logs', 'off.wifi')}>
        {tx('logs', 'off.below')}
      </Note>
    );
  }
  if (kind === 'radar' && status?.radar === false) {
    return (
      <Note tone="info" icon={<SatelliteDishIcon />} title={tx('logs', 'off.radar')}>
        {tx('logs', 'off.below')}
      </Note>
    );
  }
  if (kind === 'debug' && status !== undefined && !debugOn(status)) {
    return (
      <Note tone="info" icon={<BugOffIcon />} title={tx('logs', 'off.debug')}>
        {tx('logs', 'page.turnOnItsCountersOrItsSnapshot')}{' '}
        <PageLinkText to={DIAGNOSTICS}>{tx('logs', 'page.performanceTuningUnderDiagnostics')}</PageLinkText>
        {tx('logs', 'page.whileChasingADropoutOlderLinesFrom')}
      </Note>
    );
  }
  if (kind === 'dns' && status !== undefined && status.dns !== true) {
    return (
      <Note tone="info" icon={<ServerOffIcon />} title={tx('logs', 'off.dns')}>
        {tx('logs', 'off.dns.body')}
      </Note>
    );
  }
  if (kind === 'crash') {
    return (
      <div className="flex flex-col gap-3">
        {empty && (
          <Note tone="success" icon={<ShieldCheckIcon />} title={tx('logs', 'crash.none')}>
            {tx('logs', 'crash.none.body')}
          </Note>
        )}
        {status?.kfence_active === false && (
          <Note tone="info" icon={<ShieldOffIcon />} title={tx('logs', 'crash.checkerOff')}>
            {tx('logs', 'page.turnItOnOn')}{' '}
            <PageLinkText to={DIAGNOSTICS}>{tx('logs', 'page.performanceTuningUnderDiagnostics')}</PageLinkText>
            {tx('logs', 'page.whileChasingACrashTheKernelThen')}
          </Note>
        )}
      </div>
    );
  }
  return null;
}

export function LogsPage(): ReactElement {
  // the log shown is in the address (#/logs/radar), so a link or the menu's search opens its tab
  const kind = tabFrom(useSubPath(), kinds, 'system');
  const navigate = useNavigate();
  const setKind = (k: LogKind): void => {
    void navigate(tabLink('logs', k, 'system'));
  };
  const [lines, setLines] = useState('500');
  const [query, setQuery] = useState('');
  const [follow, setFollow] = useState(true);
  const [hideBanip, setHideBanip] = useState(false);
  const box = useRef<HTMLPreElement>(null);

  const { data: status } = useLive(logsQueries.status());
  const banip = hasBanip(kind, status);
  const hidden = banip && hideBanip;
  const { data, error, refresh } = useLive(logsQueries.log(kind, Number(lines), follow, hidden));
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (data?.lines ?? []).filter((l) => q === '' || l.toLowerCase().includes(q));
  }, [data, query]);

  useEffect(() => {
    if (follow && box.current !== null) box.current.scrollTop = box.current.scrollHeight;
  }, [shown, follow]);

  const download = (): void => {
    const url = URL.createObjectURL(new Blob([`${(data?.lines ?? []).join('\n')}\n`], { type: 'text/plain' }));
    const a = document.createElement('a');
    a.href = url;
    a.download = `${kind}-log-${hidden ? 'without-banip-' : ''}${new Date().toISOString().slice(0, 19).replaceAll(':', '')}.txt`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const where = source(kind, status);
  const reports = (status?.crash_reports ?? 0) + (status?.memory_reports ?? 0);
  const title = kinds.find((k) => k.id === kind)?.title ?? tx('logs', 'tabs.label');

  return (
    <>
      <PageHeader title={tx('logs', 'page.logs')} description={tx('logs', 'description')} />
      <div className="flex flex-col gap-4">
        <Card className="gap-0 pt-4 pb-5">
          <div className="px-5">
            <Tabs
              label={tx('logs', 'tabs.label')}
              prefix="logs"
              value={kind}
              onChange={setKind}
              items={kinds.map((k) => ({
                id: k.id,
                label:
                  k.id === 'crash' && reports > 0 ? (
                    <span className="inline-flex items-center gap-1.5">
                      {k.label}
                      <span className="inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-destructive-subtle px-1.5 text-xs font-medium text-destructive tabular">
                        {String(reports)}
                        <span className="sr-only"> {tx('logs', 'page.reports')}</span>
                      </span>
                    </span>
                  ) : (
                    k.label
                  ),
              }))}
            />
          </div>
          <TabPanel prefix="logs" id={kind} value={kind}>
            <CardContent className="flex flex-col gap-4 pt-4">
              <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
                <h2 className="text-base font-semibold">{title}</h2>
                <p className="text-sm text-muted-foreground tabular">
                  {data === undefined
                    ? tx('logs', 'lines.loading')
                    : tx('logs', 'page.ofLines', {
                        length: String(shown.length),
                        length2: String(data.lines.length),
                        value: data.truncated === true ? tx('logs', 'page.theNewestThatFitInOneReply') : '',
                        value2: where === '' ? '' : `, ${where}`,
                      })}
                </p>
              </div>
              <OffNote kind={kind} status={status} empty={data?.lines.length === 0} />
              <div className="flex flex-wrap items-center gap-2">
                <div className="relative min-w-0 flex-1 basis-56">
                  <SearchIcon
                    className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
                    aria-hidden
                  />
                  <Input
                    aria-label={tx('logs', 'filter.label')}
                    placeholder={placeholders[kind]}
                    className="pl-9"
                    value={query}
                    onChange={(e) => {
                      setQuery(e.target.value);
                    }}
                  />
                </div>
                <Select value={lines} onValueChange={setLines}>
                  <SelectTrigger className="w-40" aria-label={tx('logs', 'linesShown.label')}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {['200', '500', '2000', '5000'].map((n) => (
                      <SelectItem key={n} value={n}>
                        <T ns="logs" k="page.lastLines" values={{ n }} />
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                {banip && (
                  <Button
                    variant="outline"
                    onClick={() => {
                      setHideBanip((h) => !h);
                    }}
                  >
                    {hidden ? <EyeIcon /> : <EyeOffIcon />}
                    {hidden ? tx('logs', 'banip.show') : tx('logs', 'banip.hide')}
                  </Button>
                )}
                <Button
                  variant="outline"
                  aria-pressed={!follow}
                  onClick={() => {
                    setFollow((f) => !f);
                  }}
                >
                  {follow ? <PauseIcon /> : <PlayIcon />}
                  {follow ? tx('logs', 'pause') : tx('logs', 'follow')}
                </Button>
                <Button variant="outline" onClick={download} disabled={data === undefined}>
                  <DownloadIcon /> {tx('logs', 'download')}
                </Button>
              </div>
              {error !== undefined && data === undefined ? (
                <LoadError error={error} retry={refresh} />
              ) : (
                <pre
                  ref={box}
                  aria-label={tx('logs', 'page.lines', { title, length: String(shown.length) })}
                  className="h-[60vh] overflow-auto rounded-lg border bg-background p-3 font-mono text-xs leading-relaxed"
                >
                  {shown.map((l, i) => {
                    const s = severity(l);
                    return (
                      <div
                        key={i}
                        className={cn(
                          'whitespace-pre-wrap',
                          s === 'error' && 'text-destructive',
                          s === 'warning' && 'text-warning',
                        )}
                      >
                        {l}
                      </div>
                    );
                  })}
                  {data !== undefined && shown.length === 0 && (
                    <div className="text-muted-foreground">
                      {data.lines.length === 0 && !hidden ? tx('logs', 'box.empty') : tx('logs', 'box.noMatch')}
                    </div>
                  )}
                </pre>
              )}
            </CardContent>
          </TabPanel>
        </Card>
        <PageBoundary fallback={null}>
          <LogSettingsCard />
        </PageBoundary>
      </div>
    </>
  );
}
