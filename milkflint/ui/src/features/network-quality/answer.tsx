import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Network quality's opening answer: the score and its rating, the internet
// ping, its worst, jitter and loss over the last 5 minutes, and each probe's
// typical time (the gateway, the internet target, each DNS server). While the
// probe is off or just started, what it does and what comes next.
import { ActivityIcon, LoaderCircleIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Card, CardContent } from '@/components/ui/card';
import { formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import type { DnsTarget, Sample, Status } from './api';
import { dnsNotes, providerName } from './dns-lines';
import { ms } from './format';
import { type Probe, type ProbeSummary, rating, type Summary, summarizeDnsServer } from './score';
import { ScoreRing } from './score-ring';

const probes: readonly { key: Probe; label: string; scaleMs: number }[] = [
  {
    key: 'gateway',
    get label(): string {
      return tx('network-quality', 'probe.gateway');
    },
    scaleMs: 50,
  },
  {
    key: 'internet',
    get label(): string {
      return tx('network-quality', 'probe.internet');
    },
    scaleMs: 200,
  },
  {
    key: 'dns',
    get label(): string {
      return tx('network-quality', 'probe.dns');
    },
    scaleMs: 400,
  },
];

/** A DNS server's row: its provider's name when it's one of the DNS page's. */
function dnsRowLabel(d: DnsTarget): string {
  const name = providerName(d.key);
  return name === undefined ? tx('network-quality', 'probe.dns') : tx('network-quality', 'dns.named', { name });
}

function ProbeBar({
  label,
  target,
  summary,
  scaleMs,
  silent = false,
  unknown = false,
}: {
  label: string;
  target: string | undefined;
  summary: ProbeSummary;
  scaleMs: number;
  /** a gateway that never answers pings: not a failure */
  silent?: boolean;
  /** a server whose address the router couldn't look up */
  unknown?: boolean;
}): ReactElement {
  const value = summary.typical;
  // nothing to go by: a gateway that never answers, a server not asked yet
  const idle = silent || summary.asked === 0;
  const failing = summary.answered === 0 && !idle;
  const pct = idle ? 0 : value === undefined ? 100 : Math.min(100, (value / scaleMs) * 100);
  const tone = idle ? 'bg-muted-foreground/30' : failing ? 'bg-destructive' : pct > 66 ? 'bg-warning' : 'bg-success';
  const none = silent
    ? tx('network-quality', 'probe.noPingReply')
    : failing
      ? tx('network-quality', 'probe.noAnswer')
      : unknown
        ? tx('network-quality', 'answer.addressNotFound')
        : '—';
  return (
    <div className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-1.5 py-2.5 sm:grid-cols-[9rem_minmax(0,1fr)_6rem]">
      <div className="min-w-0">
        <div className="text-sm font-medium">{label}</div>
        <div className="truncate font-mono text-xs text-muted-foreground">{target ?? '—'}</div>
      </div>
      <div className="col-span-2 row-start-2 h-2 overflow-hidden rounded-full bg-muted sm:col-span-1 sm:col-start-2 sm:row-start-1">
        <div
          className={cn('h-full rounded-full transition-[width] duration-slow', tone)}
          style={{ width: `${String(Math.max(pct, 2))}%` }}
        />
      </div>
      <div
        className={cn('text-right text-sm font-medium tabular', failing && 'text-destructive', idle && 'text-muted-foreground')}
      >
        {idle || value === undefined ? none : ms(value)}
        {!failing && !idle && summary.loss > 0 && (
          <div className="text-xs font-normal text-warning">
            <T ns="network-quality" k="answer.lost" values={{ value: formatPercent(summary.loss) }} />
          </div>
        )}
      </div>
    </div>
  );
}

function Stat({ label, value, hint }: { label: string; value: string; hint: string }): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-2xl font-semibold tracking-tight tabular">{value}</dd>
      <dd className="text-xs text-muted-foreground">{hint}</dd>
    </div>
  );
}

function Frame({ badge, description, children }: { badge: ReactNode; description: string; children: ReactNode }): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('network-quality', 'now.title')} status={description} action={badge} />
      <CardContent className="flex flex-col gap-5">{children}</CardContent>
    </Card>
  );
}

/** The probe is off: what it does and costs, and how to turn it on. */
export function QualityOff(): ReactElement {
  return (
    <Frame
      badge={<Badge variant="outline">{tx('network-quality', 'off.badge')}</Badge>}
      description={tx('network-quality', 'off.description')}
    >
      <p className="max-w-prose text-sm">{tx('network-quality', 'off.body')}</p>
    </Frame>
  );
}

export function QualityNow({
  status,
  samples,
  recent,
  summary,
}: {
  status: Status;
  samples: readonly Sample[];
  recent: readonly Sample[];
  summary: Summary;
}): ReactElement {
  const interval = status.interval ?? 5;
  if (samples.length === 0) {
    return (
      <Frame
        badge={<Badge variant="info">{tx('network-quality', 'measuring.badge')}</Badge>}
        description={tx('network-quality', 'measuring.description', { interval: String(interval) })}
      >
        <Note tone="info" icon={<LoaderCircleIcon className="animate-spin" />} title={tx('network-quality', 'measuring.title')}>
          {tx('network-quality', 'measuring.body')}
        </Note>
      </Frame>
    );
  }
  const r = summary.score === undefined ? undefined : rating(summary.score);
  const targets = status.targets;
  const dnsTargets = targets?.dns_servers ?? [];
  const stale = status.now - (samples[samples.length - 1]?.t ?? 0) > interval * 3 + 5;
  const internet = summary.probes.internet;
  const dnsRows = dnsTargets.map((d) => {
    const s = summarizeDnsServer(recent, d.key);
    return { d, summary: s, unknown: s.asked === 0 && (d.addr ?? null) === null };
  });
  return (
    <Frame
      badge={
        r === undefined ? (
          <Badge variant="secondary">{tx('network-quality', 'now.noScore')}</Badge>
        ) : (
          <Badge variant={r.tone}>{r.label}</Badge>
        )
      }
      description={tx('network-quality', 'now.description', { interval: String(interval) })}
    >
      {stale && (
        <Note tone="warning" icon={<ActivityIcon />} title={tx('network-quality', 'stale.title')}>
          {tx('network-quality', 'stale.body')}
        </Note>
      )}
      <div className="grid gap-6 xl:grid-cols-2 xl:gap-0">
        <div className="flex flex-col gap-4 xl:pr-6">
          <div className="flex flex-col items-start gap-6 sm:flex-row sm:items-center">
            <ScoreRing score={summary.score} />
            <dl className="grid w-full grid-cols-2 gap-x-6 gap-y-4">
              <Stat
                label={tx('network-quality', 'stat.ping.label')}
                value={internet.typical === undefined ? '—' : ms(internet.typical)}
                hint={tx('network-quality', 'stat.ping.hint')}
              />
              <Stat
                label={tx('network-quality', 'stat.worst.label')}
                value={internet.worst === undefined ? '—' : ms(internet.worst)}
                hint={tx('network-quality', 'stat.worst.hint')}
              />
              <Stat
                label={tx('network-quality', 'stat.jitter.label')}
                value={summary.jitter === undefined ? '—' : ms(summary.jitter)}
                hint={tx('network-quality', 'stat.jitter.hint')}
              />
              <Stat
                label={tx('network-quality', 'stat.loss.label')}
                value={formatPercent(internet.loss)}
                hint={tx('network-quality', 'stat.loss.hint')}
              />
            </dl>
          </div>
          <p className="text-xs text-muted-foreground">
            <T
              ns="network-quality"
              k="answer.theScoreIsOutOf100From"
              values={{
                value: summary.dnsLeftOut ? '' : tx('network-quality', 'answer.dNSSpeed'),
                value2: summary.gatewaySilent ? '' : tx('network-quality', 'answer.andTheGateway'),
              }}
            />
          </p>
        </div>
        <section aria-labelledby="nq-response" className="flex flex-col border-t pt-4 xl:border-t-0 xl:border-l xl:pt-0 xl:pl-6">
          <h3 id="nq-response" className="text-sm font-medium">
            {tx('network-quality', 'response.title')}
          </h3>
          <p className="text-xs text-muted-foreground">{tx('network-quality', 'response.description')}</p>
          <div className="divide-y">
            {probes.map((p) =>
              p.key === 'dns' && dnsTargets.length > 0 && recent.some((s) => s.dns_servers !== undefined) ? (
                // a row per DNS server devices’ lookups go to
                dnsRows.map(({ d, summary: s, unknown }) => (
                  <ProbeBar
                    key={`dns:${d.key}`}
                    label={dnsRowLabel(d)}
                    scaleMs={p.scaleMs}
                    summary={s}
                    unknown={unknown}
                    target={`${targets?.dns_domain ?? ''} @ ${d.addr ?? d.host}`}
                  />
                ))
              ) : (
                <ProbeBar
                  key={p.key}
                  label={p.label}
                  scaleMs={p.scaleMs}
                  summary={summary.probes[p.key]}
                  silent={p.key === 'gateway' && summary.gatewaySilent}
                  target={
                    p.key === 'gateway'
                      ? (targets?.gateway ?? undefined)
                      : p.key === 'internet'
                        ? targets?.internet
                        : targets === null
                          ? undefined
                          : `${targets.dns_domain} @ ${targets.dns_server}`
                  }
                />
              ),
            )}
          </div>
          {dnsNotes(
            dnsRows.map((r) => r.d.key),
            dnsRows.filter((r) => r.unknown).map((r) => r.d.key),
          ).map((n) => (
            <p key={n} className="pt-2 text-xs text-muted-foreground">
              {n}
            </p>
          ))}
          {summary.gatewaySilent && (
            <p className="pt-2 text-xs text-muted-foreground">{tx('network-quality', 'response.gatewaySilent')}</p>
          )}
        </section>
      </div>
    </Frame>
  );
}
