import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Performance tuning's expert options, each with what it does now beside it:
// the CPUs' threads and receive interrupts, how the internet port groups
// what it receives (GRO), how Smart Queue treats ECN and L4S, and the Wi-Fi
// driver's queue. Every control names the option it writes under "Why?".
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { ExperimentalBadge } from '@/components/experimental';
import { Field } from '@/components/field';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { formatBitrate, formatNumber } from '@/lib/format';
import { NO_SPLIT_GSO_KBIT, type Whole } from '../sqm/gso';
import { explain } from '@/components/explain';
import type { GroPort, TuningStatus } from './api';
import type { SetForm } from './essentials';
import {
  AQL_OWN_TOTAL,
  type AqlTotal,
  aqlAutoTotal,
  ecnDropChoices,
  ecnDropLabel,
  ecnNow,
  l4sChoices,
  l4sLabel,
  l4sNow,
  retriesLabel,
  retryChoices,
  rxDelayLabel,
  rxDelayOptions,
  switchNow,
  voAggrChoices,
  voAggrLabel,
} from './knobs';
import { NowRow } from './now-row';
import {
  type Aql,
  aqlHighOf,
  aqlInUse,
  type Errors,
  type Gro,
  groLabels,
  groNow,
  automaticGroHint,
  forwardingSettings,
  groSizes,
  holdMs,
  sizeLabel,
  type TuningData,
  type TuningForm,
  type UdpFwd,
} from './model';

const mf = (section: string, option: string): string => `milkflint.${section}.${option}`;

/** "Hardware offloading is on": a line at the top of a card whose settings it passes by. */
function WedLine({ children }: { children: string }): ReactElement {
  return <p className="py-3 text-sm text-muted-foreground">{children}</p>;
}

const notYetText = (): string => tx('tuning', 'expert.thisImageDoesntHaveItYet');

/** An experimental on/off setting: its switch with the label beside it, held off where the image lacks it (one already on can still go off) */
function ExperimentalSwitch({
  id,
  checked,
  missing,
  onChange,
}: {
  id: string;
  checked: boolean;
  missing: boolean;
  onChange: (on: boolean) => void;
}): ReactElement {
  return (
    <span className="flex items-center gap-3">
      <Switch id={id} checked={checked} disabled={missing && !checked} onCheckedChange={onChange} />
      <ExperimentalBadge />
    </span>
  );
}

export function CpuCard({
  form,
  saved,
  status,
  rss,
  set,
}: {
  form: TuningForm;
  /** the settings as saved: an interrupt delay the page no longer offers stays a choice until it's saved away */
  saved: TuningForm;
  status: TuningStatus | undefined;
  rss: boolean;
  set: SetForm;
}): ReactElement {
  const knobs = status?.knobs;
  const now = knobs?.rx_delay;
  const choices = rxDelayOptions(saved.rxDelay, form.rxDelay);
  // where the image lacks a parameter: only known once the router said
  const pdmaStagMissing = knobs?.pdma_stag === null;
  const perRingMissing = knobs?.rx_dim_per_ring === null;
  const qdmaMissing = knobs?.qdma_tx_dim === null;
  return (
    <Card>
      <CardHeading title={tx('tuning', 'cpu.title')} description={tx('tuning', 'cpu.description')} />
      <CardContent className="divide-y">
        {rss ? (
          <>
            <Field
              id="pdmaStag"
              label={tx('tuning', 'dialogs.letRSSSpreadWhatTheLANPorts')}
              status={pdmaStagMissing ? notYetText() : undefined}
              {...explain(tx('tuning', 'expert.pdmaStagWhy'), [mf('steering', 'pdma_stag')])}
            >
              <ExperimentalSwitch
                id="pdmaStag"
                checked={form.pdmaStag}
                missing={pdmaStagMissing}
                onChange={(v) => {
                  set('pdmaStag', v);
                }}
              />
            </Field>
            {knobs !== undefined && !pdmaStagMissing && (
              <NowRow label={tx('tuning', 'expert.switchTagInUseNow')}>{switchNow(knobs.pdma_stag)}</NowRow>
            )}
          </>
        ) : (
          <p className="py-3.5 text-sm text-muted-foreground">{tx('tuning', 'expert.lanPortsNeedRss')}</p>
        )}
        <Field
          id="rxDelay"
          label={tx('tuning', 'cpu.rxDelay.label')}
          {...explain(tx('tuning', 'expert.shorterReceivedPacketsReachTheirCPUSooner'), [mf('steering', 'rx_delay')])}
        >
          <Select
            value={form.rxDelay === '' ? 'default' : form.rxDelay}
            onValueChange={(v) => {
              set('rxDelay', v === 'default' ? '' : v);
            }}
          >
            <SelectTrigger id="rxDelay">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {choices.map((v) => (
                <SelectItem key={v === '' ? 'default' : v} value={v === '' ? 'default' : v}>
                  {v === ''
                    ? tx('tuning', 'expert.default', { value: rxDelayLabel('') })
                    : v === '0'
                      ? tx('tuning', 'cpu.rxDelay.noLimit')
                      : rxDelayLabel(v)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {status !== undefined && (
          <NowRow label={tx('tuning', 'inUseNow')}>
            {now === null || now === undefined ? tx('tuning', 'now.notInImage') : rxDelayLabel(now)}
          </NowRow>
        )}
        <Field
          id="rxDimPerRing"
          label={tx('tuning', 'dialogs.eachReceiveRingPicksItsOwnInterrupt')}
          status={perRingMissing ? notYetText() : undefined}
          {...explain(tx('tuning', 'expert.theEthernetsAdaptiveModerationPicksEachReceive'), [mf('steering', 'rx_dim_per_ring')])}
        >
          <ExperimentalSwitch
            id="rxDimPerRing"
            checked={form.rxDimPerRing}
            missing={perRingMissing}
            onChange={(v) => {
              set('rxDimPerRing', v);
            }}
          />
        </Field>
        {knobs !== undefined && !perRingMissing && (
          <NowRow label={tx('tuning', 'expert.perRingDelaysInUseNow')}>{switchNow(knobs.rx_dim_per_ring)}</NowRow>
        )}
        <Field
          id="qdmaTxDim"
          label={tx('tuning', 'dialogs.sendCompleteInterruptsFollowSendingsOwnModeration')}
          status={qdmaMissing ? notYetText() : undefined}
          {...explain(tx('tuning', 'expert.theInterruptsThatSaySentPacketsAre'), [mf('steering', 'qdma_tx_dim')])}
        >
          <ExperimentalSwitch
            id="qdmaTxDim"
            checked={form.qdmaTxDim}
            missing={qdmaMissing}
            onChange={(v) => {
              set('qdmaTxDim', v);
            }}
          />
        </Field>
        {knobs !== undefined && !qdmaMissing && (
          <NowRow label={tx('tuning', 'expert.sendCompleteModerationInUseNow')}>{switchNow(knobs.qdma_tx_dim)}</NowRow>
        )}
      </CardContent>
    </Card>
  );
}

export function GroCard({
  form,
  data,
  port,
  set,
}: {
  form: TuningForm;
  data: TuningData;
  port: GroPort | undefined;
  set: SetForm;
}): ReactElement {
  const dev = port?.dev ?? tx('tuning', 'expert.theInternetPort');
  const q = data.sqm;
  const groHint: Record<Gro, string> = {
    auto: automaticGroHint(port, form.groMax),
    fraglist: tx('tuning', 'expert.aGroupKeepsItsPacketsSoThe'),
    plain: tx('tuning', 'expert.thePacketsAreMergedIntoOneIn'),
    off: tx('tuning', 'gro.hint.off'),
  };
  return (
    <Card>
      <CardHeading title={tx('tuning', 'gro.title')} description={tx('tuning', 'gro.description', { dev })} />
      <CardContent className="divide-y">
        <Field id="gro" label="GRO" {...explain(groHint[form.gro], [mf('gro', 'mode')])}>
          <Select
            value={form.gro}
            onValueChange={(v) => {
              set('gro', v as Gro);
            }}
          >
            <SelectTrigger id="gro">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">{tx('tuning', 'expert.automaticDefault')}</SelectItem>
              <SelectItem value="fraglist">{groLabels.fraglist}</SelectItem>
              <SelectItem value="plain">{groLabels.plain}</SelectItem>
              <SelectItem value="off">{groLabels.off}</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        <Field
          id="udpFwd"
          label={tx('tuning', 'gro.udpFwd.label')}
          {...explain(tx('tuning', 'expert.letsPlainGROGroupForwardedUDPToo'), [mf('gro', 'udp_fwd')])}
        >
          <Select
            value={form.udpFwd}
            onValueChange={(v) => {
              set('udpFwd', v as UdpFwd);
            }}
          >
            <SelectTrigger id="udpFwd">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">{tx('tuning', 'expert.automaticOnWithPlainGRODefault')}</SelectItem>
              <SelectItem value="on">{tx('tuning', 'gro.udpFwd.on')}</SelectItem>
              <SelectItem value="off">{tx('tuning', 'now.offload.off')}</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        <Field
          id="whole"
          label={tx('tuning', 'dialogs.smartQueueKeepsGroupedPacketsWhole')}
          status={q === undefined || q.download <= 0 ? tx('tuning', 'gro.whole.notShaping') : undefined}
          {...explain(
            q === undefined || q.download <= 0
              ? tx('tuning', 'gro.whole.text')
              : tx('tuning', 'expert.wholeSavesCPUSplitLetsAPing', {
                  value: holdMs(65536, q.download),
                  value2: formatNumber(q.download / 1000),
                  value3: q.multiQueue ? tx('tuning', 'expert.longerInEachMultiQueueCAKEQueue') : '',
                }),
            [mf('gro', 'whole'), `sqm.${q?.section ?? '<queue>'}.iqdisc_opts (no-split-gso)`],
          )}
        >
          <Select
            value={form.whole}
            disabled={q === undefined}
            onValueChange={(v) => {
              set('whole', v as Whole);
            }}
          >
            <SelectTrigger id="whole">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">
                {tx('tuning', 'gro.whole.auto', { value: formatBitrate(NO_SPLIT_GSO_KBIT[form.priority] * 1000) })}
              </SelectItem>
              <SelectItem value="on">{tx('tuning', 'gro.whole.on')}</SelectItem>
              <SelectItem value="off">{tx('tuning', 'expert.neverSplitEachOneUp')}</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        <Field
          id="groMax"
          label={tx('tuning', 'gro.max.label')}
          {...explain(
            tx('tuning', 'expert.plainOrFraglistNoGroupIsBigger', {
              value: form.gro === 'off' ? tx('tuning', 'expert.notInUseNow') : '',
            }),
            [mf('gro', 'max_size')],
          )}
        >
          <Select
            value={form.groMax === '' ? 'default' : form.groMax}
            onValueChange={(v) => {
              set('groMax', v === 'default' ? '' : v);
            }}
          >
            <SelectTrigger id="groMax">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[...groSizes, ...(groSizes.includes(form.groMax) ? [] : [form.groMax])].map((v) => (
                <SelectItem key={v === '' ? 'default' : v} value={v === '' ? 'default' : v}>
                  {v === '' ? tx('tuning', 'gro.max.auto') : sizeLabel(v)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {port !== undefined && (
          <>
            <NowRow label={tx('tuning', 'gro.now.inUseOn', { dev: port.dev })}>{groNow(port)}</NowRow>
            <NowRow label={tx('tuning', 'gro.now.smartQueue')}>
              {port.whole ? tx('tuning', 'expert.keepsGroupedPacketsWhole') : tx('tuning', 'expert.splitsGroupedPacketsUp')}
            </NowRow>
            <NowRow label={tx('tuning', 'now.offload')}>
              {port.offload ? tx('tuning', 'gro.now.offloadOn') : tx('tuning', 'gro.now.offloadOff')}
            </NowRow>
          </>
        )}
      </CardContent>
    </Card>
  );
}

export function EcnCard({
  form,
  status,
  targetMs,
  set,
  wedOn,
}: {
  form: TuningForm;
  status: TuningStatus | undefined;
  /** the queue delay Smart Queue aims for, ms; null if it isn't known */
  targetMs: number | null;
  set: SetForm;
  /** hardware offloading with WED is on, and Smart Queue off for it */
  wedOn: boolean;
}): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('tuning', 'ecn.title')} description={tx('tuning', 'ecn.description')} />
      <CardContent className="divide-y">
        {wedOn && <WedLine>{tx('tuning', 'ecn.wed')}</WedLine>}
        <Field
          id="ecnDrop"
          label={tx('tuning', 'ecn.drop.label')}
          {...explain(tx('tuning', 'ecn.drop.text'), [mf('cake', 'ecn_drop')])}
        >
          <Select
            value={form.ecnDrop === '' ? 'default' : form.ecnDrop}
            onValueChange={(v) => {
              set('ecnDrop', v === 'default' ? '' : v);
            }}
          >
            <SelectTrigger id="ecnDrop">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[...ecnDropChoices, ...(ecnDropChoices.includes(form.ecnDrop) ? [] : [form.ecnDrop])].map((v) => (
                <SelectItem key={v === '' ? 'default' : v} value={v === '' ? 'default' : v}>
                  {v === ''
                    ? tx('tuning', 'expert.default', { value: ecnDropLabel('') })
                    : v === '0'
                      ? tx('tuning', 'expert.asCAKEUpstream', { value: ecnDropLabel(v) })
                      : ecnDropLabel(v)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {status !== undefined && (
          <NowRow label={tx('tuning', 'inUseNow')}>{ecnNow(status.knobs.cake_ecn, status.knobs.cake_loaded)}</NowRow>
        )}
        <Field id="l4s" label={tx('tuning', 'ecn.l4s.label')} {...explain(tx('tuning', 'ecn.l4s.text'), [mf('cake', 'l4s')])}>
          <Select
            value={form.l4s === '' ? 'default' : form.l4s}
            onValueChange={(v) => {
              set('l4s', v === 'default' ? '' : v);
            }}
          >
            <SelectTrigger id="l4s">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[...l4sChoices, ...(l4sChoices.includes(form.l4s) ? [] : [form.l4s])].map((v) => (
                <SelectItem key={v === '' ? 'default' : v} value={v === '' ? 'default' : v}>
                  {l4sLabel(v, targetMs)}
                  {v === ''
                    ? tx('tuning', 'essentials.default')
                    : v === '0'
                      ? tx('tuning', 'expert.asCAKEUpstream2')
                      : v === '60'
                        ? tx('tuning', 'expert.shorterQueueLessSpeed')
                        : v === '200'
                          ? tx('tuning', 'expert.moreSpeedLongerQueue')
                          : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {status !== undefined && (
          <NowRow label={tx('tuning', 'ecn.l4s.inUse')}>
            {l4sNow(status.knobs.cake_l4s, status.knobs.cake_loaded, targetMs)}
          </NowRow>
        )}
      </CardContent>
    </Card>
  );
}

export function AqlCard({
  form,
  errors,
  status,
  set,
  wedOn,
}: {
  form: TuningForm;
  errors: Errors;
  status: TuningStatus | undefined;
  set: SetForm;
  /** hardware offloading with WED is on: what it forwards passes these settings by */
  wedOn: boolean;
}): ReactElement {
  const radios = status?.radios ?? [];
  const first = radios[0];
  const same =
    first !== undefined && radios.every((r) => r.low === first.low && r.high === first.high && r.threshold === first.threshold);
  const high = aqlHighOf(form);
  const retriesNow = status?.knobs.wifi_retries ?? null;
  const voAggrNow = status?.knobs.wifi_vo_aggr ?? null;
  const tokensLoaded = status?.knobs.wifi_indexed_tokens ?? null;
  const tokens = status?.tx_tokens ?? null;
  return (
    <Card>
      <CardHeading title={tx('tuning', 'aql.title')} description={tx('tuning', 'aql.description')} />
      <CardContent className="divide-y">
        {wedOn && <WedLine>{tx('tuning', 'aql.wed')}</WedLine>}
        <Field id="aql" label={tx('tuning', 'aql.label')} {...explain(tx('tuning', 'aql.text'), [mf('wifi', 'aql_be')])}>
          <Select
            value={form.aql}
            onValueChange={(v) => {
              set('aql', v as Aql);
            }}
          >
            <SelectTrigger id="aql">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="default">{tx('tuning', 'expert.25005000SDefault')}</SelectItem>
              <SelectItem value="off">{tx('tuning', 'expert.500012000SMac80211sOwn')}</SelectItem>
              <SelectItem value="custom">{tx('tuning', 'aql.custom')}</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        {form.aql === 'custom' && (
          <>
            <Field id="aqlLow" label={tx('tuning', 'aql.low.label')} hint={tx('tuning', 'aql.low.hint')} error={errors.aqlLow}>
              <Input
                id="aqlLow"
                inputMode="numeric"
                className="w-28 tabular"
                value={form.aqlLow}
                aria-invalid={errors.aqlLow !== undefined}
                aria-describedby={errors.aqlLow === undefined ? undefined : 'aqlLow-error'}
                onChange={(e) => {
                  set('aqlLow', e.target.value.trim());
                }}
              />
            </Field>
            <Field
              id="aqlHigh"
              label={tx('tuning', 'aql.high.label')}
              hint={tx('tuning', 'aql.high.hint')}
              error={errors.aqlHigh}
            >
              <Input
                id="aqlHigh"
                inputMode="numeric"
                className="w-28 tabular"
                value={form.aqlHigh}
                aria-invalid={errors.aqlHigh !== undefined}
                aria-describedby={errors.aqlHigh === undefined ? undefined : 'aqlHigh-error'}
                onChange={(e) => {
                  set('aqlHigh', e.target.value.trim());
                }}
              />
            </Field>
          </>
        )}
        <Field
          id="aqlTotal"
          label={tx('tuning', 'aql.total.label')}
          {...explain(tx('tuning', 'aql.total.text'), [mf('wifi', 'aql_threshold')])}
          error={errors.aqlTotal}
        >
          <Select
            value={form.aqlTotal}
            onValueChange={(v) => {
              set('aqlTotal', v as AqlTotal);
            }}
          >
            <SelectTrigger id="aqlTotal">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="auto">
                {Number.isNaN(high)
                  ? tx('tuning', 'aql.total.autoFactorDefault')
                  : form.aql === 'off'
                    ? tx('tuning', 'expert.sDefaultWithMac80211sLimits', { value: formatNumber(aqlAutoTotal(high, true)) })
                    : tx('tuning', 'expert.s12TimesTheHighLimit', { value: formatNumber(aqlAutoTotal(high, false)) })}
              </SelectItem>
              {(form.aql !== 'off' || form.aqlTotal === 'own') && (
                <SelectItem value="own">
                  <T ns="tuning" k="expert.sMac80211sOwn" values={{ value: formatNumber(AQL_OWN_TOTAL) }} />
                </SelectItem>
              )}
              <SelectItem value="custom">{tx('tuning', 'aql.custom')}</SelectItem>
            </SelectContent>
          </Select>
        </Field>
        {form.aqlTotal === 'custom' && (
          <Field
            id="aqlTotalCustom"
            label={tx('tuning', 'aql.total.customLabel')}
            hint={tx('tuning', 'expert.sFromTheHighLimitTo50', { value: Number.isNaN(high) ? '' : ` (${formatNumber(high)})` })}
          >
            <Input
              id="aqlTotalCustom"
              inputMode="numeric"
              className="w-28 tabular"
              value={form.aqlTotalCustom}
              aria-invalid={errors.aqlTotal !== undefined}
              onChange={(e) => {
                set('aqlTotalCustom', e.target.value.trim());
              }}
            />
          </Field>
        )}
        {status !== undefined &&
          (same || first === undefined ? (
            <NowRow
              label={
                radios.length > 1
                  ? tx('tuning', 'expert.queueLimitInUseNowRadios', { length: String(radios.length) })
                  : tx('tuning', 'aql.inUseNow')
              }
            >
              {first === undefined ? tx('tuning', 'aql.noRadios') : aqlInUse(first)}
            </NowRow>
          ) : (
            radios.map((r) => (
              <NowRow key={r.phy} label={tx('tuning', 'aql.inUseNowRadio', { phy: r.phy })}>
                {aqlInUse(r)}
              </NowRow>
            ))
          ))}
        <Field
          id="retries"
          label={tx('tuning', 'aql.retries.label')}
          {...explain(tx('tuning', 'aql.retries.text'), [mf('wifi', 'retries')])}
        >
          <Select
            value={form.retries === '' ? 'default' : form.retries}
            onValueChange={(v) => {
              set('retries', v === 'default' ? '' : v);
            }}
          >
            <SelectTrigger id="retries">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {[...retryChoices, ...(retryChoices.includes(form.retries) ? [] : [form.retries])].map((v) => (
                <SelectItem key={v === '' ? 'default' : v} value={v === '' ? 'default' : v}>
                  {v === '' ? tx('tuning', 'expert.defaultAsStock', { value: retriesLabel('') }) : retriesLabel(v)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {retriesNow !== null && <NowRow label={tx('tuning', 'aql.retries.inUse')}>{retriesLabel(retriesNow)}</NowRow>}
        <Field
          id="voAggr"
          label={tx('tuning', 'aql.voAggr.label')}
          {...explain(tx('tuning', 'aql.voAggr.text'), [mf('wifi', 'vo_aggr')])}
        >
          <Select
            value={form.voAggr === '' ? 'on' : form.voAggr}
            onValueChange={(v) => {
              set('voAggr', v === 'on' ? '' : v);
            }}
          >
            <SelectTrigger id="voAggr">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {voAggrChoices.map((v) => (
                <SelectItem key={v === '' ? 'on' : v} value={v === '' ? 'on' : v}>
                  {voAggrLabel(v)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </Field>
        {voAggrNow !== null && (
          <NowRow label={tx('tuning', 'aql.voAggr.inUse')}>
            {voAggrNow ? tx('tuning', 'gro.udpFwd.on') : tx('tuning', 'now.offload.off')}
          </NowRow>
        )}
        <Field
          id="indexedTokens"
          label={tx('tuning', 'dialogs.indexedWiFiTXTokens')}
          {...explain(tx('tuning', 'expert.letsTheWiFiDriverLookUp'), [mf('wifi', 'indexed_tokens')])}
        >
          <Switch
            id="indexedTokens"
            checked={form.indexedTokens}
            onCheckedChange={(on) => {
              set('indexedTokens', on);
            }}
          />
        </Field>
        {tokens !== null ? (
          <NowRow label={tx('tuning', 'expert.indexedTokensInUseNow')}>
            {tokens.mode === 'indexed'
              ? tx('tuning', 'gro.udpFwd.on')
              : tokens.reason === 'WED active'
                ? tx('tuning', 'expert.offWhileWEDIsActive')
                : tx('tuning', 'expert.offIDR', { value: tokens.reason !== null ? `, ${tokens.reason}` : '' })}
          </NowRow>
        ) : status?.wed?.active === true ? (
          <NowRow label={tx('tuning', 'expert.indexedTokensInUseNow')}>{tx('tuning', 'expert.offWhileWEDIsActive')}</NowRow>
        ) : tokensLoaded !== null ? (
          <NowRow label={tx('tuning', 'expert.tokenSettingAtDriverLoad')}>
            {tokensLoaded ? tx('tuning', 'gro.udpFwd.on') : tx('tuning', 'now.offload.off')}
          </NowRow>
        ) : null}
      </CardContent>
    </Card>
  );
}

export function ForwardingCard({
  form,
  status,
  set,
}: {
  form: TuningForm;
  status: TuningStatus | undefined;
  set: SetForm;
}): ReactElement {
  return (
    <Card>
      <CardHeading
        title={tx('tuning', 'expert.packetForwarding')}
        description={tx('tuning', 'expert.theseSettingsApplyAsSoonAsYou')}
      />
      <CardContent className="divide-y">
        {forwardingSettings.map(({ id, section, option, label, hint }) => {
          const live = status?.knobs[option];
          return (
            <div key={id} role="group" aria-label={label}>
              <Field id={id} label={label} {...explain(hint, [mf(section, option)])}>
                <Switch
                  id={id}
                  checked={form[id]}
                  onCheckedChange={(on) => {
                    set(id, on);
                  }}
                />
              </Field>
              <NowRow label={tx('tuning', 'inUseNow')}>
                {live === undefined ? '…' : live === null ? tx('tuning', 'expert.unavailable') : switchNow(live)}
              </NowRow>
            </div>
          );
        })}
      </CardContent>
    </Card>
  );
}
