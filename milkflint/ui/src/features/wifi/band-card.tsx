import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A band's card on Networks & radios, the whole band in one place: whether
// it's on air and how it's doing now, its network (name, security, password,
// the QR code to join it), then its radio (radio-card.tsx).
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { ArrowDownIcon, ArrowUpIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useState } from 'react';
import { snrHint } from '@/lib/snr';
import { TimeChart } from '@/components/charts/time-chart';
import { Field } from '@/components/field';
import { QrCode } from '@/components/qr-code';
import { Badge } from '@/components/ui/badge';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { formatBitrate, formatBytes, formatPercent } from '@/lib/format';
import { wifiQrText } from '@/lib/qr';
import { cn } from '@/lib/utils';
import { explain } from '@/components/explain';
import { channelLabel, LIVE_POLL_MS, LIVE_WINDOW_S, type LiveBand, modeLabel } from './live';
import { bandLabel, cipherAfter, networkErrors, type RadioForm, type RadioOptions } from './model';
import { SecurityFields } from './security-fields';
import type { RegRule } from '@/lib/api/wireless';
import { RadioFields } from './radio-card';

type Set = <K extends keyof RadioForm>(key: K, value: RadioForm[K]) => void;

const LUCI_WIRELESS = '/cgi-bin/luci/admin/network/wireless';

function StatusBadge({ live }: { live: LiveBand | undefined }): ReactElement | null {
  if (live === undefined) return null;
  switch (live.state) {
    case 'online':
      return <Badge variant="success">{tx('wifi', 'status.online')}</Badge>;
    case 'off':
      return <Badge variant="outline">{tx('wifi', 'status.off')}</Badge>;
    case 'failed':
      return <Badge variant="destructive">{tx('wifi', 'status.failed')}</Badge>;
    case 'checking':
    case 'starting':
      return <Badge variant="warning">{tx('wifi', 'status.starting')}</Badge>;
  }
}

/** One line under the band's name: what it runs on, or why it isn't on air and what to do. */
function StatusLine({
  live,
  form,
  onShowRadar,
}: {
  live: LiveBand | undefined;
  form: RadioForm;
  onShowRadar: (() => void) | undefined;
}): ReactNode {
  if (live === undefined)
    return (
      <span className="inline-block h-4 w-48 rounded-md bg-muted align-middle motion-safe:animate-pulse">
        <span className="sr-only">{tx('wifi', 'state.reading')}</span>
      </span>
    );
  switch (live.state) {
    case 'online':
      return [channelLabel(live), modeLabel(live.htmode)].filter((x) => x !== undefined).join(' · ');
    case 'off':
      return form.enabled ? tx('wifi', 'state.offTurnsOn') : tx('wifi', 'state.offSwitch');
    case 'failed':
      return (
        <>
          {tx('wifi', 'bandCard.theNetworkCouldntStart')}{' '}
          <Link {...pageLink('logs')} className="font-medium text-foreground underline underline-offset-2">
            {tx('wifi', 'bandCard.theSystemLog')}
          </Link>{' '}
          {tx('wifi', 'bandCard.saysWhyFilterHostapd')}
        </>
      );
    case 'checking':
      return (
        <>
          {tx('wifi', 'state.checking')}
          {onShowRadar !== undefined && (
            <>
              {' '}
              <button type="button" onClick={onShowRadar} className="cursor-pointer font-medium link">
                {tx('wifi', 'state.radarLink')}
              </button>
            </>
          )}
        </>
      );
    case 'starting':
      return tx('wifi', 'state.starting');
  }
}

/**
 * A reading: its label, its value and a second line, kept even when empty, so
 * the bands' cards keep the same rows and their settings below line up.
 */
function Stat({
  label,
  value,
  sub,
  subTitle,
  subStrong = false,
}: {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  subTitle?: string;
  subStrong?: boolean;
}): ReactElement {
  return (
    <div className="flex min-w-0 flex-col">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="flex min-w-0 flex-col">
        <span className="text-sm font-medium [overflow-wrap:anywhere] tabular">{value}</span>
        <span
          title={subTitle}
          className={cn(
            '[overflow-wrap:anywhere] tabular',
            subStrong ? 'text-sm font-medium' : 'text-xs text-muted-foreground',
            subTitle !== undefined && 'cursor-help',
          )}
        >
          {sub ?? '\u00a0'}
        </span>
      </dd>
    </div>
  );
}

/** A rate or total going down to the band's devices, or up from them: an arrow and the word for screen readers. */
function Way({ way, children, className }: { way: 'down' | 'up'; children: ReactNode; className?: string }): ReactElement {
  const Icon = way === 'down' ? ArrowDownIcon : ArrowUpIcon;
  return (
    <span className={cn('inline-flex items-center gap-1', className)}>
      <Icon className={cn('size-[1em] shrink-0', way === 'down' ? 'text-chart-2' : 'text-chart-1')} aria-hidden />
      <span className="sr-only">{way === 'down' ? tx('wifi', 'way.down') : tx('wifi', 'way.up')}</span>
      {children}
    </span>
  );
}

/** What the band is doing now: throughput, devices, the weakest signal, airtime, noise. */
function LiveStats({ b }: { b: LiveBand }): ReactElement {
  let peak = 1_000_000;
  for (const [, v] of b.history) {
    if (v !== null && v > peak) peak = v;
  }
  const to = b.history[b.history.length - 1]?.[0] ?? 0;
  const from = to - LIVE_WINDOW_S;
  const weakest = b.weakest;
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-baseline gap-x-5 gap-y-1 text-lg font-semibold tabular">
          <Way way="down">{b.down === undefined ? '—' : formatBitrate(b.down)}</Way>
          <Way way="up">{b.up === undefined ? '—' : formatBitrate(b.up)}</Way>
        </div>
        <figure className="flex flex-col gap-1">
          {/* a baseline under the line, so a quiet band reads as a flat chart, not a stray mark */}
          <div className="border-b border-border">
            <TimeChart
              lines={[{ label: tx('wifi', 'live.sparkline'), color: 'var(--chart-1)', points: b.history, area: true }]}
              from={from}
              to={Math.max(to, from + 1)}
              max={peak}
              step={LIVE_POLL_MS / 1000}
              format={formatBitrate}
              label={tx('wifi', 'live.sparkline')}
              className="h-8 w-full"
              bare
            />
          </div>
          <figcaption className="flex justify-between text-xs text-muted-foreground">
            <span>{tx('wifi', 'live.caption')}</span>
            <span>{tx('wifi', 'live.now')}</span>
          </figcaption>
        </figure>
      </div>
      <dl className="grid grid-cols-3 gap-x-4 gap-y-2.5">
        <Stat
          label={tx('wifi', 'live.devices')}
          value={b.clients}
          sub={b.guests === undefined ? undefined : tx('wifi', 'bandCard.onOtherNetworks', { guests: String(b.guests) })}
        />
        <Stat
          label={tx('wifi', 'live.weakest')}
          value={weakest === undefined ? '—' : `${String(weakest.signal)} dBm`}
          sub={
            weakest === undefined
              ? undefined
              : [weakest.snr === undefined ? undefined : tx('wifi', 'live.snr', { snr: String(weakest.snr) }), weakest.name]
                  .filter((x) => x !== undefined)
                  .join(' · ')
          }
          {...(weakest?.snr === undefined ? {} : { subTitle: snrHint() })}
        />
        <Stat label={tx('wifi', 'live.airtime')} value={b.airtime === undefined ? '—' : formatPercent(b.airtime)} />
        <Stat label={tx('wifi', 'live.noise')} value={b.noise === undefined ? '—' : `${String(b.noise)} dBm`} />
        <Stat label={tx('wifi', 'live.txpower')} value={b.txpower === undefined ? '—' : `${String(b.txpower)} dBm`} />
        <Stat
          label={tx('wifi', 'live.since')}
          value={b.sent === undefined ? '—' : <Way way="down">{formatBytes(b.sent)}</Way>}
          sub={b.received === undefined ? undefined : <Way way="up">{formatBytes(b.received)}</Way>}
          subStrong
        />
      </dl>
    </div>
  );
}

/**
 * The QR code to join the band's network as saved (the router broadcasts
 * that until a save), with a larger one to point a camera at.
 */
function JoinCode({ saved, edited }: { saved: RadioForm; edited: boolean }): ReactElement | null {
  const [large, setLarge] = useState(false);
  if (!saved.enabled || saved.iface === undefined || saved.ssid === '') return null;
  // OWE is open to the phone; enterprise networks need a username, which the code can't carry
  const encryption = saved.encryption === 'owe' ? 'none' : saved.encryption;
  if (encryption !== 'none' && !/^(psk|sae)/.test(encryption))
    return (
      <p className="border-t py-3.5 text-xs text-muted-foreground @min-[28rem]:max-w-32 @min-[28rem]:border-t-0">
        {tx('wifi', 'join.enterprise')}
      </p>
    );
  const text = wifiQrText(saved.ssid, encryption, saved.key, saved.hidden);
  return (
    <div className="flex items-center gap-4 border-t py-3.5 @min-[28rem]:flex-col @min-[28rem]:gap-2 @min-[28rem]:border-t-0 @min-[28rem]:pb-0">
      <button
        type="button"
        onClick={() => {
          setLarge(true);
        }}
        aria-label={tx('wifi', 'join.larger', { ssid: saved.ssid })}
        className="shrink-0 cursor-pointer rounded-lg border bg-white p-1 transition-colors duration-fast hover:border-primary"
      >
        <QrCode text={text} label={tx('wifi', 'join.qr', { ssid: saved.ssid })} className="block size-24 @min-[28rem]:size-28" />
      </button>
      <div className="flex min-w-0 flex-col gap-0.5 @min-[28rem]:max-w-32 @min-[28rem]:items-center @min-[28rem]:text-center">
        <span className="text-sm font-medium">{tx('wifi', 'join.title')}</span>
        <span className="text-xs text-muted-foreground">{edited ? tx('wifi', 'join.edited') : tx('wifi', 'join.select')}</span>
      </div>
      <Dialog open={large} onOpenChange={setLarge}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T ns="wifi" k="bandCard.joinWithACamera" values={{ value: bandLabel(saved.band) }} />
            </DialogTitle>
            <DialogDescription>
              <T ns="wifi" k="join.dialogDescription" values={{ ssid: saved.ssid }} />
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col items-center gap-1.5">
            <QrCode
              text={text}
              label={tx('wifi', 'join.qr', { ssid: saved.ssid })}
              className="size-60 rounded-lg border bg-white p-1"
            />
            <span className="text-xs text-muted-foreground">{saved.ssid}</span>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

export function BandCard({
  form,
  saved,
  live,
  onChange: set,
  onShowRadar,
  options,
  rules,
}: {
  form: RadioForm;
  /** The band as saved: what's on air, and what its QR code joins */
  saved: RadioForm;
  live: LiveBand | undefined;
  onChange: Set;
  /** Scrolls to the radar card, for a 5 GHz band waiting on a radar check */
  onShowRadar: (() => void) | undefined;
  /** What the radio can do, for its section of the card */
  options: RadioOptions | undefined;
  /** The country's rules, for each channel's power limit */
  rules: readonly RegRule[] | undefined;
}): ReactElement {
  const errors = networkErrors(form);
  const id = (field: string): string => `${form.radio}-${field}`;
  const band = bandLabel(form.band);
  const iface = form.iface;
  const credentialsEdited =
    form.ssid !== saved.ssid || form.key !== saved.key || form.encryption !== saved.encryption || form.hidden !== saved.hidden;

  return (
    <Card aria-labelledby={id('title')}>
      <CardHeader className="flex-wrap items-start justify-between gap-x-4 gap-y-2">
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <CardTitle id={id('title')}>{band}</CardTitle>
            <StatusBadge live={live} />
          </div>
          <CardDescription>
            <StatusLine live={live} form={form} onShowRadar={onShowRadar} />
          </CardDescription>
        </div>
        <div className="flex shrink-0 items-center gap-2.5">
          {form.enabled !== saved.enabled && (
            <span className="text-xs font-medium text-muted-foreground">
              {form.enabled ? tx('wifi', 'card.onWhenSaved') : tx('wifi', 'card.offWhenSaved')}
            </span>
          )}
          <Switch
            checked={form.enabled}
            onCheckedChange={(v) => {
              set('enabled', v);
            }}
            aria-label={tx('wifi', 'card.switch', { band })}
          />
        </div>
      </CardHeader>
      <CardContent className="flex flex-1 flex-col gap-4">
        {live?.state === 'online' && <LiveStats b={live} />}
        {/* one list of the band's settings, network then radio, the QR code beside its top; the foot
            sits at the bottom, so side-by-side cards of different lengths still line up */}
        <div className="@container flex flex-1 flex-col border-t">
          <div className="grid flex-1 grid-rows-[auto_auto_auto_1fr] @min-[28rem]:grid-cols-[minmax(0,1fr)_auto] @min-[28rem]:grid-rows-[auto_auto_1fr] @min-[28rem]:gap-x-6">
            {iface === undefined ? (
              <p className="py-4 text-sm text-muted-foreground">
                {tx('wifi', 'bandCard.thisBandHasNoNetworkOfIts')}{' '}
                <a href={LUCI_WIRELESS} className="font-medium link">
                  {tx('wifi', 'bandCard.setOneUpInLuCI')}
                </a>
                .
              </p>
            ) : (
              <div className="divide-y">
                <Field
                  id={id('ssid')}
                  label={tx('wifi', 'ssid.label')}
                  error={errors.ssid}
                  {...explain(tx('wifi', 'ssid.hint'), [`wireless.${iface}.ssid`])}
                >
                  <Input
                    id={id('ssid')}
                    value={form.ssid}
                    maxLength={32}
                    aria-invalid={errors.ssid !== undefined}
                    aria-describedby={errors.ssid === undefined ? undefined : `${id('ssid')}-error`}
                    onChange={(e) => {
                      set('ssid', e.target.value);
                    }}
                  />
                </Field>
                <SecurityFields
                  at={form.radio}
                  aps={[iface]}
                  network={form}
                  error={errors.key}
                  securityError={errors.encryption}
                  onSecurity={(v) => {
                    set('encryption', v);
                    set('cipher', cipherAfter(form.cipher, v, (form.extraKeys?.length ?? 0) > 0));
                  }}
                  onPassword={(v) => {
                    set('key', v);
                  }}
                />
              </div>
            )}
            <div className="@min-[28rem]:col-start-2 @min-[28rem]:row-span-2 @min-[28rem]:row-start-1">
              <JoinCode saved={saved} edited={credentialsEdited} />
            </div>
            <RadioFields
              form={form}
              options={options}
              rules={rules}
              liveHtmode={live?.state === 'online' ? live.htmode : undefined}
              onChange={set}
            />
          </div>
        </div>
      </CardContent>
    </Card>
  );
}
