// The Nearby networks page's opening answer: for each of this router's bands,
// how crowded its channel is and where it's quietest, by the last scan; then
// the scan itself (every band, or one) and what it costs.
import { ChevronRightIcon, ClockIcon, InfoIcon, LoaderCircleIcon, RadarIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Skeleton } from '@/components/ui/skeleton';
import { T, tx, useT } from '@/i18n';
import type { RegRule } from '@/lib/api/wireless';
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import type { ScannedNetwork } from './api';
import { type BandAnswer, bandAnswer, type BandState, type Block, blockLabel, howLong, type Radio } from './model';
import { bandLabel } from './spectrum';

function StateBadge({ state }: { state: BandState }): ReactElement {
  const t = useT('wifi-scan');
  switch (state) {
    case 'off':
      return <Badge variant="outline">{t('answer.badge.off')}</Badge>;
    case 'unscanned':
      return <Badge variant="secondary">{t('answer.badge.unscanned')}</Badge>;
    case 'clear':
      return <Badge variant="success">{t('answer.badge.clear')}</Badge>;
    case 'shared':
      return <Badge variant="info">{t('answer.badge.shared')}</Badge>;
    case 'quieter':
      return <Badge variant="warning">{t('answer.badge.quieter')}</Badge>;
  }
}

/** "36 or 40", each with what a radar channel means */
function blocksText(blocks: readonly Block[]): string {
  const items = blocks.map((b) =>
    b.dfs ? tx('wifi-scan', 'answer.blockDfs', { channels: blockLabel(b.channels) }) : blockLabel(b.channels),
  );
  const [first = '', ...rest] = items;
  return rest.reduce((list, item) => tx('wifi-scan', 'answer.or', { list, item }), first);
}

function WifiLink({ children }: { children: ReactNode }): ReactElement {
  return (
    <Link {...pageLink('wifi')} className="inline-flex items-center gap-0.5 font-medium link underline-offset-4">
      {children}
      <ChevronRightIcon className="size-4" aria-hidden />
    </Link>
  );
}

/** What the scan says about the band, in sentences. */
function BandText({ radio, a }: { radio: Radio; a: BandAnswer }): ReactElement {
  const t = useT('wifi-scan');
  const band = bandLabel(radio.band);
  const wide = radio.width > 20 ? 'yes' : 'no';
  const link = (c: ReactNode): ReactElement => <WifiLink>{c}</WifiLink>;
  if (a.state === 'off')
    return (
      <p className="text-sm text-muted-foreground">
        <T ns="wifi-scan" k="answer.off" values={{ link }} />
      </p>
    );
  if (a.state === 'unscanned') return <p className="text-sm text-muted-foreground">{t('answer.unscanned', { wide })}</p>;
  const name = a.loudest?.ssid ?? t('answer.hidden');
  return (
    <>
      <p className="text-sm">
        {a.sharing === 0
          ? t('answer.clear', { wide })
          : a.loudest === undefined
            ? t('answer.sharing', { n: a.sharing, wide })
            : a.loudest.signal === null
              ? t('answer.sharingLoudest', { n: a.sharing, wide, name })
              : t('answer.sharingLoudestAt', { n: a.sharing, wide, name, dbm: String(a.loudest.signal) })}{' '}
        <span className="text-muted-foreground">
          {a.heard === 0 ? t('answer.heardNone', { band }) : t('answer.heard', { n: a.heard, band })}
        </span>
      </p>
      {a.move !== undefined ? (
        <p className="text-sm">
          <T
            ns="wifi-scan"
            k={a.move.dfs ? 'answer.moveDfs' : 'answer.move'}
            values={{ width: String(radio.width), channels: blockLabel(a.move.channels), link }}
          />
        </p>
      ) : (
        a.heard > 0 && (
          <p className="text-sm text-muted-foreground">{t('answer.quietest', { band, width: String(radio.width) })}</p>
        )
      )}
      {a.free !== undefined && (
        <Note tone="info" icon={<InfoIcon />} className="text-muted-foreground">
          {t('answer.free', { blocks: blocksText(a.free.blocks), width: a.free.width, yours: String(radio.width) })}
        </Note>
      )}
    </>
  );
}

function BandRow({
  radio,
  a,
  listening,
  scanOne,
}: {
  radio: Radio;
  a: BandAnswer;
  /** This band is being scanned now. */
  listening: boolean;
  /** The button that scans this band alone, where there's a choice. */
  scanOne: ReactNode;
}): ReactElement {
  const t = useT('wifi-scan');
  return (
    <li className="flex flex-col gap-2 px-5 py-4">
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-semibold">{bandLabel(radio.band)}</h3>
            {listening ? (
              <Badge variant="info">
                <LoaderCircleIcon className="motion-safe:animate-spin" aria-hidden />
                {t('answer.badge.listening')}
              </Badge>
            ) : (
              <StateBadge state={a.state} />
            )}
          </div>
          {a.where !== undefined && (
            <p className="text-xs text-muted-foreground tabular">
              {t(radio.auto ? 'answer.yoursAuto' : 'answer.yours', { where: a.where, width: String(radio.width) })}
            </p>
          )}
        </div>
        {scanOne}
      </div>
      <BandText radio={radio} a={a} />
    </li>
  );
}

export function ScanAnswer({
  radios,
  networks,
  rules,
  scanned,
  listening,
  scanning,
  scannable,
  status,
  stale,
  onScan,
}: {
  /** Undefined while they load. */
  radios: readonly Radio[] | undefined;
  networks: readonly ScannedNetwork[];
  rules: readonly RegRule[] | undefined;
  /** The bands the last scan listened on. */
  scanned: ReadonlySet<string>;
  /** The radios (phys) being scanned now. */
  listening: ReadonlySet<string>;
  scanning: boolean;
  /** The radios that can scan: on air. */
  scannable: readonly Radio[];
  /** The last scan, in a line. */
  status: string;
  /** Seconds since the last scan, when it's old enough to say so. */
  stale: number | undefined;
  onScan: (radios: readonly Radio[]) => void;
}): ReactElement {
  const t = useT('wifi-scan');
  const all =
    scannable.length === 2
      ? t('scan.both')
      : scannable.length > 2
        ? t('scan.every')
        : scannable[0] === undefined
          ? t('scan.plain')
          : t('scan.band', { band: bandLabel(scannable[0].band) });
  return (
    <Card className="gap-0 pb-0">
      <CardHeading title={t('legend.yourChannels')} description={t('answer.description')} />
      {radios === undefined ? (
        <div className="flex flex-col gap-3 px-5 py-4">
          <Skeleton className="h-20 rounded-lg" />
          <Skeleton className="h-20 rounded-lg" />
        </div>
      ) : (
        <ul className="mt-2 divide-y border-t">
          {radios.map((r) => {
            const canScan = scannable.includes(r);
            return (
              <BandRow
                key={r.radio}
                radio={r}
                a={bandAnswer(r, networks, rules, scanned.has(r.band))}
                listening={scanning && r.phy !== undefined && listening.has(r.phy)}
                scanOne={
                  scannable.length > 1 &&
                  canScan && (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={scanning}
                      aria-label={t('scan.only', { band: bandLabel(r.band) })}
                      onClick={() => {
                        onScan([r]);
                      }}
                    >
                      {t('scan.this')}
                    </Button>
                  )
                }
              />
            );
          })}
        </ul>
      )}
      <div className="flex flex-col gap-3 border-t px-5 py-4">
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
          <p className="text-sm font-medium tabular">{status}</p>
          {scannable.length > 0 && (
            <Button
              disabled={scanning}
              onClick={() => {
                onScan(scannable);
              }}
            >
              {scanning ? <LoaderCircleIcon className="motion-safe:animate-spin" /> : <RadarIcon />}
              {scanning ? t('scan.scanning') : all}
            </Button>
          )}
        </div>
        {stale !== undefined && (
          <Note tone="warning" icon={<ClockIcon />}>
            {t('scan.stale', { time: howLong(stale) })}
          </Note>
        )}
        <p className="text-xs text-muted-foreground">{t('scan.cost')}</p>
      </div>
    </Card>
  );
}
