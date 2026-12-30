import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A band's radio, in the band's card under its network's fields: its Wi-Fi
// mode, width, channel and power, then the rarely changed (a hidden name, a
// random address, a forced cipher, beamforming), all shown; the card's foot
// points to the Wi-Fi driver page for the rest.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Field } from '@/components/field';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { RegRule } from '@/lib/api/wireless';
import { blockOf, describeBlock, widthOf } from './channels';
import { explain } from '@/components/explain';
import {
  channelLimit,
  cipherOption,
  cipherOptions,
  modesFor,
  noFaster,
  type RadioForm,
  type RadioOptions,
  standardsFor,
  usable,
  widthAllowed,
} from './model';
import { Note } from '@/components/note';
import { onBand, standardBlocked, standardLabel } from './net-standard';

type Set = <K extends keyof RadioForm>(key: K, value: RadioForm[K]) => void;

export function RadioFields({
  form,
  options,
  rules,
  liveHtmode,
  onChange: set,
}: {
  form: RadioForm;
  options: RadioOptions | undefined;
  /** The country's rules, for each channel's power limit. */
  rules: readonly RegRule[] | undefined;
  /** What the radio runs now (HE20), while it's on the air: 2.4 GHz may run narrower than it's set to. */
  liveHtmode?: string | undefined;
  onChange: Set;
}): ReactElement {
  const id = (field: string): string => `${form.radio}-${field}`;
  const radio = `wireless.${form.radio}`;
  const iface = form.iface === undefined ? undefined : `wireless.${form.iface}`;
  const dfs = new Set(options?.dfs ?? []);
  const channels = (options?.channels ?? []).filter((c) => usable(c, rules) && (form.allowDfs || !dfs.has(c.mhz)));
  const hasCurrent = form.channel === 'auto' || channels.some((c) => String(c.channel) === form.channel);
  const available = modesFor(form.band, options?.htmodes);
  const standards = standardsFor(form.band, available);
  const standard = standards.find((s) => s.value === `${form.modePrefix}:${form.requireMode}`);
  // Widths the chosen channel may have in the country (on Auto: any channel
  // it may pick); the radio itself offers every width it can do.
  const widthsOn = (channel: string, widths: readonly string[]): string[] => {
    const all = options?.channels ?? [];
    if (rules === undefined || all.length === 0) return [...widths];
    const candidates = channel === 'auto' ? channels : all.filter((c) => String(c.channel) === channel);
    return widths.filter((w) => candidates.some((c) => widthAllowed(form.band, c.channel, Number(w), all, rules)));
  };
  // the 20 MHz channels the chosen channel and width take up (unknown on Auto)
  const width = form.modePrefix === 'NOHT' || form.width === '' ? 20 : Number(form.width);
  const block = form.channel === 'auto' ? undefined : blockOf(form.band, Number(form.channel), width);
  // 5 and 6 GHz blocks are fixed; 2.4 GHz pairs with the channel 4 above (1–6) or below (7–13)
  const fixedBlocks = form.band !== '2g';
  const widestOn = (channel: string, prefix: string): string =>
    widthsOn(channel, available.find((m) => m.prefix === prefix)?.widths ?? []).at(-1) ?? '';
  const modeWidths = widthsOn(form.channel, available.find((m) => m.prefix === form.modePrefix)?.widths ?? []);
  // The radio lists powers up to what the channel it's on now allows, which
  // needn't be the one chosen here; go by the chosen channel's rule (on Auto,
  // the most any channel it may pick allows: the radio holds to the one it picks).
  const limitFor = (channel: string): number | undefined => {
    if (rules === undefined) return undefined;
    const limits = channels
      .filter((c) => channel === 'auto' || String(c.channel) === channel)
      .flatMap((c) => channelLimit(rules, c.mhz) ?? []);
    return limits.length === 0 ? undefined : Math.max(...limits);
  };
  const limit = limitFor(form.channel);
  const powers = Array.from({ length: limit ?? Math.max(0, ...(options?.txpowers ?? [])) }, (_, i) => i + 1);
  const savedPower = form.txpower === '' ? undefined : Number(form.txpower);
  // none for Open or a mode set elsewhere: a cipher saved with one stays as it is
  const ciphers = cipherOptions.filter((c) => (c.modes as readonly string[]).includes(form.encryption));
  const cipher = form.cipher === '' ? undefined : cipherOption(form.cipher);
  const cipherHint =
    form.cipher === ''
      ? form.encryption === 'psk-mixed'
        ? tx('wifi', 'cipher.hint.autoMixed')
        : tx('wifi', 'cipher.hint.auto')
      : cipher === undefined
        ? tx('wifi', 'setOutside')
        : cipher.value === 'ccmp'
          ? tx('wifi', 'cipher.hint.ccmp')
          : tx('wifi', 'radioCard.forBroadcastsToEveryDeviceToo', { label: cipher.label });
  const cipherWarning =
    cipher?.warning === undefined
      ? undefined
      : [
          cipher.warning,
          form.encryption === 'sae-mixed' ? tx('wifi', 'radioCard.mostWPA2DevicesHaveOnlyCCMP') : '',
          cipher.value === 'tkip+ccmp' ? '' : noFaster(),
        ]
          .filter((s) => s !== '')
          .join(' ');
  const beamformingShown = ['VHT', 'HE', 'EHT'].includes(form.modePrefix);
  const htmode = form.modePrefix === 'NOHT' ? 'NOHT' : `${form.modePrefix}${form.width}`;
  // its networks that leave out a standard this mode makes devices have: no device could join them
  const shutOut = (options?.olderNets ?? []).filter(
    (n) => standardBlocked(n.standard, form.band, form.requireMode) !== undefined,
  );
  const force40Shown = form.band === '2g' && form.modePrefix !== 'NOHT' && form.width === '40';
  const liveWidth = liveHtmode === undefined ? undefined : widthOf(liveHtmode);

  return (
    // two cells of the band card's grid: the radio's fields under the network's, and the card's foot
    <>
      <div className="divide-y border-t @min-[28rem]:col-start-1">
        <Field
          id={id('mode')}
          label={tx('wifi', 'mode.label')}
          {...explain(
            tx('wifi', 'radioCard.theNewestStandardTheRadioRunsAnd', {
              value: standard?.hint ?? tx('wifi', 'setOutside'),
              htmode,
              value2: form.requireMode === '' ? '' : tx('wifi', 'radioCard.requireMode', { requireMode: form.requireMode }),
            }),
            [`${radio}.htmode`, `${radio}.require_mode`],
          )}
        >
          <Select
            value={`${form.modePrefix}:${form.requireMode}`}
            onValueChange={(v) => {
              const [prefix = '', requireMode = ''] = v.split(':');
              set('modePrefix', prefix);
              set('requireMode', requireMode);
              // keep the width if the new mode has it on this channel, otherwise the widest it has
              const widths = widthsOn(form.channel, available.find((m) => m.prefix === prefix)?.widths ?? []);
              if (!widths.includes(form.width)) set('width', widths.at(-1) ?? '');
            }}
          >
            <SelectTrigger id={id('mode')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {standards.map((s) => (
                <SelectItem key={s.value} value={s.value}>
                  {s.label}
                </SelectItem>
              ))}
              {standard === undefined && (
                <SelectItem value={`${form.modePrefix}:${form.requireMode}`}>
                  <T
                    ns="wifi"
                    k="radioCard.setElsewhere"
                    values={{
                      modePrefix: form.modePrefix,
                      value:
                        form.requireMode === '' ? '' : tx('wifi', 'radioCard.requireMode', { requireMode: form.requireMode }),
                    }}
                  />
                </SelectItem>
              )}
            </SelectContent>
          </Select>
          {shutOut.length > 0 && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              {shutOut
                .map((n) =>
                  tx('wifi', 'radioCard.showsOnly', { ssid: n.ssid, value: standardLabel(onBand(n.standard, form.band)) }),
                )
                .join('; ')}
              {tx('wifi', 'radioCard.withThisModeNoDeviceCanJoin')}{' '}
              {shutOut.length === 1 ? tx('wifi', 'radioCard.it') : tx('wifi', 'radioCard.them')}
              {tx('wifi', 'radioCard.chooseAModeThatLetsOlderDevices')}{' '}
              {shutOut.length === 1 ? tx('wifi', 'radioCard.its') : tx('wifi', 'radioCard.their')}{' '}
              {tx('wifi', 'radioCard.wiFiStandardOn')}{' '}
              <Link {...pageLink('subnets')} className="font-medium link">
                {tx('wifi', 'radioCard.subnetsVLANs')}
              </Link>
              .
            </Note>
          )}
        </Field>
        {form.modePrefix !== 'NOHT' && (
          <Field
            id={id('width')}
            label={tx('wifi', 'width.label')}
            {...explain(tx('wifi', 'width.hint'), [`${radio}.htmode`])}
            // an error, not an explanation: it shows in every theme
            error={
              modeWidths.includes(form.width)
                ? undefined
                : tx('wifi', 'radioCard.cantBeMHzWideInThisCountry', {
                    value:
                      form.channel === 'auto'
                        ? tx('wifi', 'radioCard.noChannel')
                        : tx('wifi', 'live.channel', { channel: form.channel }),
                    width: form.width,
                  })
            }
          >
            <Select
              value={form.width}
              onValueChange={(v) => {
                set('width', v);
              }}
            >
              <SelectTrigger id={id('width')} aria-invalid={!modeWidths.includes(form.width)}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {modeWidths.map((w) => (
                  <SelectItem key={w} value={w}>
                    {w} MHz
                  </SelectItem>
                ))}
                {!modeWidths.includes(form.width) && (
                  <SelectItem value={form.width}>
                    <T ns="wifi" k="width.notAllowed" values={{ width: form.width }} />
                  </SelectItem>
                )}
              </SelectContent>
            </Select>
          </Field>
        )}
        {force40Shown && (
          <Field
            id={id('force40')}
            label={tx('wifi', 'radioCard.stayAt40MHz')}
            status={
              liveWidth !== undefined && liveWidth < 40
                ? tx('wifi', 'radioCard.runningAtMHzNow', {
                    liveWidth: String(liveWidth),
                    value: form.force40 ? '' : tx('wifi', 'radioCard.itFoundOtherNetworksNearbyWhenIt'),
                  })
                : undefined
            }
            {...explain(tx('wifi', 'radioCard.byWiFisRulesA24'), [`${radio}.noscan`])}
          >
            <Switch
              id={id('force40')}
              checked={form.force40}
              onCheckedChange={(v) => {
                set('force40', v);
              }}
            />
          </Field>
        )}
        <Field
          id={id('channel')}
          label={tx('wifi', 'channel.label')}
          {...explain(
            block === undefined
              ? tx('wifi', 'channel.hint.auto')
              : block.length === 1
                ? tx('wifi', 'radioCard.one20MHzChannel', {
                    value: dfs.size > 0 ? tx('wifi', 'radioCard.dFSMarksTheOnesThatNeedA') : '',
                  })
                : tx('wifi', 'radioCard.atMHzThisTakesUpChannelsChannel', {
                    width: String(width),
                    value: describeBlock(form.band, block),
                    value2: fixedBlocks ? tx('wifi', 'radioCard.whicheverOfThemYouPick') : '',
                    channel: form.channel,
                  }),
            [`${radio}.channel`],
          )}
        >
          <Select
            value={form.channel}
            onValueChange={(v) => {
              set('channel', v);
              // a width the new channel can't have would stop the network starting
              if (form.modePrefix !== 'NOHT' && !widthsOn(v, [form.width]).includes(form.width))
                set('width', widestOn(v, form.modePrefix));
              // a power above the new channel's limit would only be cut back to it
              const next = limitFor(v);
              if (savedPower !== undefined && next !== undefined && savedPower > next) set('txpower', '');
            }}
          >
            <SelectTrigger id={id('channel')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">{tx('wifi', 'channel.auto')}</SelectItem>
              {channels.map((c) => (
                <SelectItem key={c.mhz} value={String(c.channel)}>
                  <T
                    ns="wifi"
                    k="radioCard.gHz"
                    values={{
                      channel: c.channel,
                      value: (c.mhz / 1000).toFixed(3),
                      value2: dfs.has(c.mhz) ? tx('wifi', 'radioCard.dFSRadarCheck') : '',
                    }}
                  />
                </SelectItem>
              ))}
              {!hasCurrent && <SelectItem value={form.channel}>{form.channel}</SelectItem>}
            </SelectContent>
          </Select>
        </Field>
        {form.band === '5g' && (options?.dfs.length ?? 0) > 0 && (
          <Field
            id={id('dfs')}
            label={tx('wifi', 'dfs.label')}
            {...explain(tx('wifi', 'dfs.hint'), [`${radio}.acs_exclude_dfs`])}
          >
            <Switch
              id={id('dfs')}
              checked={form.allowDfs}
              onCheckedChange={(v) => {
                set('allowDfs', v);
                // a DFS channel picked by hand can't stay when they're not allowed
                const current = (options?.channels ?? []).find((c) => String(c.channel) === form.channel);
                if (!v && current !== undefined && dfs.has(current.mhz)) set('channel', 'auto');
              }}
            />
          </Field>
        )}
        <Field
          id={id('txpower')}
          label={tx('wifi', 'live.txpower')}
          {...explain(
            limit === undefined
              ? tx('wifi', 'txpower.hint.unknown')
              : form.channel === 'auto'
                ? tx('wifi', 'txpower.hint.auto', { limit: String(limit) })
                : tx('wifi', 'txpower.hint.channel', { limit: String(limit), channel: form.channel }),
            [`${radio}.txpower`],
          )}
        >
          <Select
            value={form.txpower === '' ? 'max' : form.txpower}
            onValueChange={(v) => {
              set('txpower', v === 'max' ? '' : v);
            }}
          >
            <SelectTrigger id={id('txpower')}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="max">{tx('wifi', 'txpower.max')}</SelectItem>
              {powers.map((d) => (
                <SelectItem key={d} value={String(d)}>
                  <T ns="wifi" k="radioCard.dBmMW" values={{ d, value: Math.round(10 ** (d / 10)) }} />
                </SelectItem>
              ))}
              {savedPower !== undefined && !powers.includes(savedPower) && (
                <SelectItem value={form.txpower}>
                  {form.txpower} dBm
                  {limit !== undefined && savedPower > limit
                    ? tx('wifi', 'radioCard.overTheLimitDBmIsUsed', { limit: String(limit) })
                    : ''}
                </SelectItem>
              )}
            </SelectContent>
          </Select>
        </Field>
        {iface !== undefined && (
          <>
            <Field
              id={id('hidden')}
              label={tx('wifi', 'hidden.label')}
              {...explain(tx('wifi', 'hidden.hint'), [`${iface}.hidden`])}
            >
              <Switch
                id={id('hidden')}
                checked={form.hidden}
                onCheckedChange={(v) => {
                  set('hidden', v);
                }}
              />
            </Field>
            <Field
              id={id('random-bssid')}
              label={tx('wifi', 'randomBssid.label')}
              {...explain(tx('wifi', 'randomBssid.hint'), [`${iface}.macaddr`])}
            >
              <Switch
                id={id('random-bssid')}
                checked={form.randomBssid}
                onCheckedChange={(v) => {
                  set('randomBssid', v);
                }}
              />
            </Field>
          </>
        )}
        {iface !== undefined && ciphers.length > 0 && (
          <Field id={id('cipher')} label={tx('wifi', 'cipher.label')} {...explain(cipherHint, [`${iface}.encryption`])}>
            <Select
              value={form.cipher === '' ? 'auto' : form.cipher}
              onValueChange={(v) => {
                set('cipher', v === 'auto' ? '' : v);
              }}
            >
              <SelectTrigger id={id('cipher')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="auto">{tx('wifi', 'cipher.auto')}</SelectItem>
                {ciphers.map((c) => (
                  <SelectItem key={c.value} value={c.value}>
                    {c.label}
                  </SelectItem>
                ))}
                {form.cipher !== '' && !ciphers.some((c) => c.value === form.cipher) && (
                  <SelectItem value={form.cipher}>
                    {cipher?.label ?? form.cipher} {tx('wifi', 'radioCard.setElsewhere2')}
                  </SelectItem>
                )}
              </SelectContent>
            </Select>
            {cipherWarning !== undefined && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                {cipherWarning}
              </Note>
            )}
          </Field>
        )}
        {beamformingShown && (
          <>
            <Field
              id={id('beamforming')}
              label={tx('wifi', 'beamforming.label')}
              {...explain(tx('wifi', 'beamforming.hint'), [`${radio}.su_beamformer`, `${radio}.he_su_beamformer`])}
            >
              <Switch
                id={id('beamforming')}
                checked={form.beamforming}
                onCheckedChange={(v) => {
                  set('beamforming', v);
                  // MU-MIMO is beamforming to several devices: it can't stay on without it
                  if (!v) set('muMimo', false);
                }}
              />
            </Field>
            <Field
              id={id('mumimo')}
              label="MU-MIMO"
              status={form.beamforming ? undefined : tx('wifi', 'muMimo.status')}
              {...explain(tx('wifi', 'muMimo.hint'), [
                `${radio}.mu_beamformer`,
                `${radio}.he_mu_beamformer`,
                `${radio}.mu_beamformee`,
              ])}
            >
              <Switch
                id={id('mumimo')}
                checked={form.muMimo}
                disabled={!form.beamforming}
                onCheckedChange={(v) => {
                  set('muMimo', v);
                }}
              />
            </Field>
          </>
        )}
      </div>
      {/* the card's foot: where the rest of the radio's settings are */}
      <p className="col-span-full self-end border-t pt-4 text-sm text-muted-foreground">
        {tx('wifi', 'radioCard.forFurtherSettingsSeeThe')}{' '}
        <Link {...pageLink('wifi-driver')} className="font-medium link">
          {tx('wifi', 'radioCard.wiFiDriverPage')}
        </Link>
        .
      </p>
    </>
  );
}
