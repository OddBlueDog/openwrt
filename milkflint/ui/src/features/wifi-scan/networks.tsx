import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// Nearby networks' first tab: the answer for each band (how crowded its
// channel is, where it's quietest) with the scan and its cost, then the radar
// of what the router hears, each band's channels by how crowded they are, and
// every network heard, which opens in a side sheet.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { InfoIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Card, CardContent } from '@/components/ui/card';
import { Skeleton } from '@/components/ui/skeleton';
import { useLive } from '@/lib/query/use-live';
import { cn, errorMessage } from '@/lib/utils';
import type { ScanState } from './api';
import { ScanAnswer } from './answer';
import { ChannelCrowding } from './crowding';
import { NetworkSheet } from './detail';
import { NetworkList } from './list';
import { useStartWifiScan, wifiScanQueries } from './queries';
import {
  ago,
  allowedChannels,
  blockLabel,
  ownChannelsOf,
  quietestLabel,
  type Radio,
  scanFailure,
  scannedBands,
  STALE_AFTER_S,
} from './model';
import { type Blip, type OwnChannel, Radar } from './radar';
import { bandLabel, bandOrder, channelLoads, emptyNarrower, layoutSectors, overlapMhz, quietest, spanOf } from './spectrum';

function Legend({ swatch, children }: { swatch: string; children: ReactNode }): ReactElement {
  return (
    <span className="inline-flex items-center gap-1.5">
      <span className={swatch} aria-hidden="true" />
      {children}
    </span>
  );
}

export function NearbyNetworks(): ReactElement {
  const radiosPoll = useLive(wifiScanQueries.radios());
  const radios = useMemo(() => radiosPoll.data ?? [], [radiosPoll.data]);
  const [fast, setFast] = useState(false);
  const scan = useLive(wifiScanQueries.scan(fast ? 1000 : 60_000));
  const start = useStartWifiScan();
  const startError = start.error === null ? undefined : errorMessage(start.error);
  const [hover, setHover] = useState<string>();
  const [selected, setSelected] = useState<string>();
  const country = radios.find((r) => r.country !== undefined)?.country;
  const reg = useLive(wifiScanQueries.regulatory(country)).data;
  const rules = reg?.rules;

  const state = scan.data;
  const running = state?.state === 'running';
  // The mutation waits for a fresh status. A scan can already be done
  // by then, even in the same second as the last one.
  const scanning = running || start.isPending;
  // keep polling quickly until the scan is over
  if (scanning !== fast) setFast(scanning);
  // while a new scan runs, the last one's results stay up
  const [lastDone, setLastDone] = useState<ScanState>();
  if (state?.state === 'done' && state !== lastDone) setLastDone(state);
  const shown = state?.state === 'done' ? state : lastDone;

  const networks = useMemo(() => shown?.networks ?? [], [shown]);
  const scanned = useMemo(() => scannedBands(shown), [shown]);
  const bands = useMemo(
    () => bandOrder.filter((b) => radios.some((r) => r.band === b) || networks.some((n) => n.band === b)),
    [radios, networks],
  );
  const sectors = useMemo(() => layoutSectors(bands), [bands]);
  const blips = useMemo(
    (): Blip[] =>
      networks.map((n) => {
        const span = radios.find((r) => r.band === n.band)?.span;
        return { network: n, shares: span !== undefined && overlapMhz(spanOf(n), span) > 0 };
      }),
    [networks, radios],
  );
  const own = useMemo(
    (): OwnChannel[] =>
      radios.flatMap((r) => (r.span === undefined ? [] : [{ band: r.band, span: r.span, label: tx('wifi-scan', 'radar.you') }])),
    [radios],
  );

  const scannable = radios.filter((r) => r.online && r.phy !== undefined);
  const listening = new Set(running ? (state.phys ?? []) : (start.variables ?? []));
  const selectedNetwork = networks.find((n) => n.bssid === selected);
  const failed = (shown?.radios ?? []).filter((r) => r.error !== null);
  const finishedAgo = shown?.finished === undefined || state === undefined ? undefined : state.now - shown.finished;
  const stale = !scanning && finishedAgo !== undefined && finishedAgo >= STALE_AFTER_S;
  const longest = Math.max(0, ...(shown?.radios ?? []).map((r) => r.duration_ms ?? 0));

  const onScan = (chosen: readonly Radio[]): void => {
    // two clicks before the page redraws (a fast double click) ask for one scan
    if (scanning) return;
    setSelected(undefined);
    const phys = chosen.flatMap((r) => (r.phy === undefined ? [] : [r.phy]));
    start.mutate(phys);
  };

  const elapsed = running ? Math.max(0, state.now - (state.started ?? state.now)) : undefined;
  const status = scanning
    ? tx('wifi-scan', 'networks.listening', { value: elapsed === undefined ? '' : ` ${String(elapsed)} s` })
    : finishedAgo === undefined
      ? state === undefined
        ? tx('wifi-scan', 'status.reading')
        : tx('wifi-scan', 'status.notScanned')
      : tx('wifi-scan', 'networks.lastScanNetworkHeard', {
          value: ago(finishedAgo),
          value2: longest > 0 ? tx('wifi-scan', 'networks.tookS', { value: (longest / 1000).toFixed(1) }) : '',
          count: networks.length,
        });
  const radarStatus = running
    ? tx('wifi-scan', 'networks.listeningS', { value: String(elapsed ?? 0) })
    : start.isPending
      ? tx('wifi-scan', 'status.listening')
      : state === undefined
        ? undefined
        : state.state === 'none'
          ? tx('wifi-scan', 'radar.notScanned')
          : networks.length === 0 && state.state === 'done'
            ? tx('wifi-scan', 'radar.nothing')
            : undefined;

  return (
    <div className="flex flex-col gap-4">
      {startError !== undefined && (
        <Alert variant="destructive" role="alert">
          <TriangleAlertIcon />
          <AlertTitle>{tx('wifi-scan', 'alert.notStarted')}</AlertTitle>
          <AlertDescription>{startError}</AlertDescription>
        </Alert>
      )}
      {state?.state === 'failed' && (
        <Alert variant="destructive">
          <TriangleAlertIcon />
          <AlertTitle>{tx('wifi-scan', 'alert.notFinished')}</AlertTitle>
          <AlertDescription>{tx('wifi-scan', 'alert.gaveUp')}</AlertDescription>
        </Alert>
      )}
      {!scanning && failed.length > 0 && (
        <Alert variant="warning">
          <TriangleAlertIcon />
          <AlertTitle>{tx('wifi-scan', 'alert.someFailed')}</AlertTitle>
          <AlertDescription>
            {failed.map((r) => (
              <p key={r.phy}>{scanFailure(r, reg)}</p>
            ))}
          </AlertDescription>
        </Alert>
      )}
      {radiosPoll.data !== undefined && scannable.length === 0 && (
        <Alert variant="info">
          <InfoIcon />
          <AlertTitle>{tx('wifi-scan', 'alert.noBand')}</AlertTitle>
          <AlertDescription>
            <p>
              {tx('wifi-scan', 'networks.aBandScansFromItsOwnNetwork')}{' '}
              <Link {...pageLink('wifi')} className="font-medium text-primary underline underline-offset-4">
                {tx('wifi-scan', 'answer.networksRadios')}
              </Link>
              {carryOn(tx('wifi-scan', 'networks.first'))}
            </p>
          </AlertDescription>
        </Alert>
      )}

      <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-5">
        <div className="lg:col-span-2">
          <ScanAnswer
            radios={radiosPoll.data}
            networks={networks}
            rules={rules}
            scanned={scanned}
            listening={listening}
            scanning={scanning}
            scannable={scannable}
            status={status}
            stale={stale ? finishedAgo : undefined}
            onScan={onScan}
          />
        </div>

        <Card className="lg:col-span-3">
          <CardHeading
            title={tx('wifi-scan', 'around.title')}
            description={finishedAgo === undefined || scanning ? tx('wifi-scan', 'around.description') : undefined}
            status={
              finishedAgo === undefined || scanning
                ? undefined
                : tx('wifi-scan', 'networks.networkScannedPickOneForItsDetails', {
                    count: networks.length,
                    value2: ago(finishedAgo),
                  })
            }
          />
          <CardContent className="flex flex-col gap-4">
            {sectors.length === 0 ? (
              <Skeleton className="mx-auto aspect-square w-full max-w-[34rem] rounded-full" />
            ) : (
              <Radar
                sectors={sectors}
                blips={blips}
                own={own}
                scanning={scanning}
                stale={stale}
                focused={hover ?? selected}
                onFocus={setHover}
                onSelect={(b) => {
                  setSelected((s) => (s === b ? undefined : b));
                }}
                status={radarStatus}
              />
            )}
            <div className="flex flex-wrap items-center justify-center gap-x-4 gap-y-1.5 text-xs text-muted-foreground">
              <Legend swatch="size-2.5 rounded-full bg-primary">{tx('wifi-scan', 'legend.sharing')}</Legend>
              <Legend swatch="size-2.5 rounded-full bg-foreground/50">{tx('wifi-scan', 'legend.elsewhere')}</Legend>
              <Legend swatch="size-2.5 rounded-full border-[1.5px] border-muted-foreground">
                {tx('wifi-scan', 'legend.hidden')}
              </Legend>
              <Legend swatch="h-2.5 w-4 rounded-sm border-t-2 border-primary bg-primary/10">
                {tx('wifi-scan', 'legend.yourChannels')}
              </Legend>
            </div>
            <p className="mx-auto max-w-md text-center text-xs text-balance text-muted-foreground">
              {tx('wifi-scan', 'around.howToRead')}
            </p>
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeading title={tx('wifi-scan', 'crowding.title')} description={tx('wifi-scan', 'crowding.description')} />
        <CardContent>
          {shown === undefined ? (
            <p className="text-sm text-muted-foreground">
              {state === undefined ? tx('wifi-scan', 'status.reading') : tx('wifi-scan', 'crowding.scanFirst')}
            </p>
          ) : (
            <div
              className={cn(
                'grid gap-6',
                bands.length > 1 && 'lg:grid-cols-[2fr_3fr]',
                bands.length > 2 && 'xl:grid-cols-[2fr_3fr_3fr]',
              )}
            >
              {bands.map((b) => {
                const radio = radios.find((r) => r.band === b);
                const here = networks.filter((n) => n.band === b);
                const allowed = allowedChannels(b, rules);
                const best = radio === undefined ? undefined : quietest(b, radio.width, here, allowed);
                const free = radio === undefined ? undefined : emptyNarrower(b, radio.width, here, allowed);
                return (
                  <section key={b} aria-label={bandLabel(b)} className="flex min-w-0 flex-col gap-2">
                    <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 text-xs">
                      <h3 className="shrink-0 text-sm font-semibold whitespace-nowrap">{bandLabel(b)}</h3>
                      <span className="flex flex-wrap gap-x-3 gap-y-1 text-muted-foreground">
                        <Legend swatch="size-2 rounded-sm bg-primary">{tx('wifi-scan', 'crowding.yours')}</Legend>
                        {best !== undefined && radio !== undefined && (
                          <Legend swatch="size-2 rounded-sm bg-success">{quietestLabel(b, radio.width, best.channels)}</Legend>
                        )}
                        {free !== undefined && (
                          <Legend swatch="size-2 rounded-sm bg-success/40">
                            <T
                              ns="wifi-scan"
                              k="networks.emptyAtMHz"
                              values={{ width: free.width, value: free.blocks.map(blockLabel).join(', ') }}
                            />
                          </Legend>
                        )}
                      </span>
                    </div>
                    {scanned.has(b) ? (
                      <ChannelCrowding
                        band={b}
                        loads={channelLoads(b, networks)}
                        own={new Set(radio?.span === undefined ? [] : ownChannelsOf(b, radio.span))}
                        quiet={best?.channels}
                        empty={free?.blocks}
                        marks={b === '5g' ? [36, 64, 100, 120, 144, 165] : [1, 61, 121, 181, 233]}
                      />
                    ) : (
                      <p className="text-sm text-muted-foreground">
                        <T ns="wifi-scan" k="networks.theLastScanDidntListenOn" values={{ value: bandLabel(b) }} />
                      </p>
                    )}
                  </section>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      <Card className="gap-0 pb-0">
        <CardHeading
          title={tx('wifi-scan', 'tab.networks')}
          status={
            networks.length === 0
              ? tx('wifi-scan', 'list.empty')
              : tx('wifi-scan', 'networks.heardPickOneForItsDetails', { length: String(networks.length) })
          }
        />
        <div className="pt-4">
          <NetworkList
            stale={stale}
            blips={blips}
            bands={bands}
            scanned={shown !== undefined}
            focused={hover}
            selected={selected}
            onFocus={setHover}
            onSelect={(b) => {
              setSelected((s) => (s === b ? undefined : b));
            }}
          />
        </div>
      </Card>

      {selectedNetwork !== undefined && (
        <NetworkSheet
          network={selectedNetwork}
          radios={radios}
          onClose={() => {
            setSelected(undefined);
            setHover(undefined);
          }}
        />
      )}
    </div>
  );
}
