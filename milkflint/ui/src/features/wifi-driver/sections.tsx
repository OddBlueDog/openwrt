import { tx } from '@/i18n/core';
// The Wi-Fi driver page's cards: each of the driver's settings for every band,
// side by side, with what it's doing now where the router can tell.
import { pageLink, useSubPath } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { Link } from '@tanstack/react-router';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useEffect } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Card, CardContent } from '@/components/ui/card';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { usePriorityEntry } from '../priority-entry';
import { PriorityShortcut } from '../priority-shortcut';
import { airtimeCostNote, airtimeMeasuring } from '../wifi/airtime';
import { AirtimeBandsTable } from '../wifi/airtime-bands';
import { AirtimeLive } from '../wifi/airtime-card';
import { explain } from '@/components/explain';
import {
  HOLD_BACK_LABELS,
  HOLD_BACK_OPTIONS,
  holdBackWhatText,
  type HoldBack,
  holdBackChoiceHint,
  holdBackChoices,
} from '../wifi/hold-back';
import { type RadioForm, type RadioOptions, validateDriver } from '../wifi/model';
import { type MuruFlag, muruEnabled, muruNow, muruOption, muruWithMaster } from '../wifi/muru';
import { qosMapChoice, qosMapHint, qosMapValue } from '../wifi/qos-map';
import {
  SPR_MODE_LABELS,
  SPR_THRESHOLDS,
  type SprMode,
  sprHint,
  sprModes,
  sprNow,
  sprOption,
  sprThresholdLabel,
} from '../wifi/spatial-reuse';
import {
  TWT_FLOWS,
  TWT_MIN_WAKES,
  TWT_PRESET_LABELS,
  TWT_PRESETS,
  TWT_STA_FLOWS,
  TWT_TRIGGER_LABELS,
  type TwtPreset,
  type TwtTrigger,
  twtChoices,
  twtIntervalLabel,
  twtMaxChoices,
  twtMinChoices,
  twtOption,
  twtPresetHint,
  twtTriggerHint,
  twtWakeLabel,
  twtWithPreset,
} from '../wifi/twt';
import { TwtLive } from '../wifi/twt-card';
import { BandColumns, NeedsWifi6, NoNetwork, NotHere, NowSection } from './band-columns';

type Set = (f: RadioForm) => <K extends keyof RadioForm>(key: K, value: RadioForm[K]) => void;

interface SectionProps {
  forms: readonly RadioForm[];
  options: Readonly<Record<string, RadioOptions>>;
  set: Set;
}

const id = (f: RadioForm, field: string): string => `${f.radio}-${field}`;
const wifi6 = (f: RadioForm): boolean => ['HE', 'EHT'].includes(f.modePrefix);

/** A select of numbers or words, the setting's choices as labelled */
function Choice<T extends string | number>({
  id: controlId,
  value,
  choices,
  label,
  onChange,
}: {
  id: string;
  value: T;
  choices: readonly T[];
  label: (v: T) => string;
  onChange: (v: string) => void;
}): ReactElement {
  return (
    <Select value={String(value)} onValueChange={onChange}>
      <SelectTrigger id={controlId}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {choices.map((c) => (
          <SelectItem key={c} value={String(c)}>
            {label(c)}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/** `saved`: the radios as the router has them, which is what it measures by */
export function AirtimeSection({
  forms,
  saved,
  set,
}: Omit<SectionProps, 'options'> & { saved: readonly RadioForm[] }): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('wifi-driver', 'airtime.title')} description={tx('wifi-driver', 'airtime.description')} />
      <CardContent className="flex flex-col gap-4">
        <BandColumns topic="airtime" forms={forms}>
          {(f) => (
            <>
              <Field
                id={id(f, 'airtime')}
                label={tx('wifi-driver', 'airtime.switch.label')}
                {...explain(tx('wifi-driver', 'airtime.switch.hint'), [
                  `milkflint.wifi.airtime_${f.band}`,
                  `milkflint.wifi.airtime_${f.band}_*`,
                ])}
              >
                <Switch
                  id={id(f, 'airtime')}
                  checked={f.airtime}
                  onCheckedChange={(v) => {
                    set(f)('airtime', v);
                  }}
                />
              </Field>
              {f.airtime && (
                <AirtimeBandsTable
                  idPrefix={id(f, 'airtime')}
                  band={f.band}
                  value={f.airtimeBands}
                  errors={validateDriver(f)}
                  onChange={(v) => {
                    set(f)('airtimeBands', v);
                  }}
                />
              )}
            </>
          )}
        </BandColumns>
        <p className="text-xs text-muted-foreground">{airtimeCostNote()}</p>
        <NowSection id="airtime-now" title={tx('wifi-driver', 'airtime.now')}>
          {airtimeMeasuring(saved) ? (
            <AirtimeLive />
          ) : (
            <p className="text-sm text-muted-foreground">{tx('wifi-driver', 'airtime.off')}</p>
          )}
        </NowSection>
      </CardContent>
    </Card>
  );
}

export function TwtSection({ forms, options, set }: SectionProps): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('wifi-driver', 'twt.title')} description={tx('wifi-driver', 'twt.description')} />
      <CardContent className="flex flex-col gap-4">
        <BandColumns topic="twt" forms={forms}>
          {(f) => {
            if (!wifi6(f)) return <NeedsWifi6 />;
            const limits = options[f.radio]?.twtLimits === true;
            const driver = (name: string): string => `milkflint.wifi.${twtOption(f.band, name)}`;
            const setTwt = (twt: RadioForm['twt']): void => {
              set(f)('twt', twt);
            };
            return (
              <>
                <Field
                  id={id(f, 'twt')}
                  label={tx('wifi-driver', 'twt.offer.label')}
                  {...explain(tx('wifi-driver', 'twt.offer.hint'), [`wireless.${f.radio}.he_twt_responder`])}
                >
                  <Switch
                    id={id(f, 'twt')}
                    checked={f.twt.on}
                    onCheckedChange={(v) => {
                      setTwt({ ...f.twt, on: v });
                    }}
                  />
                </Field>
                {f.twt.on && limits && (
                  <Field
                    id={id(f, 'twtPreset')}
                    label={tx('wifi-driver', 'twt.preset.label')}
                    {...explain(tx('wifi-driver', 'sections.theLimitsGoToTheDriverAt', { value: twtPresetHint(f.twt.preset) }), [
                      driver('*'),
                    ])}
                  >
                    <Choice
                      id={id(f, 'twtPreset')}
                      value={f.twt.preset}
                      choices={[...(Object.keys(TWT_PRESETS) as TwtPreset[]), 'custom' as const]}
                      label={(p) => TWT_PRESET_LABELS[p]}
                      onChange={(v) => {
                        setTwt(twtWithPreset(f.twt, v as TwtPreset | 'custom'));
                      }}
                    />
                  </Field>
                )}
                {f.twt.on && limits && f.twt.preset === 'custom' && (
                  <>
                    <Field
                      id={id(f, 'twtMax')}
                      label={tx('wifi-driver', 'twt.max.label')}
                      {...explain(tx('wifi-driver', 'twt.max.hint'), [driver('max_interval')])}
                    >
                      <Choice
                        id={id(f, 'twtMax')}
                        value={f.twt.maxIntervalMs}
                        choices={twtMaxChoices(f.twt)}
                        label={twtIntervalLabel}
                        onChange={(v) => {
                          setTwt({ ...f.twt, maxIntervalMs: Number(v) });
                        }}
                      />
                    </Field>
                    <Field
                      id={id(f, 'twtMin')}
                      label={tx('wifi-driver', 'twt.min.label')}
                      {...explain(tx('wifi-driver', 'twt.min.hint'), [driver('min_interval')])}
                    >
                      <Choice
                        id={id(f, 'twtMin')}
                        value={f.twt.minIntervalMs}
                        choices={twtMinChoices(f.twt)}
                        label={twtIntervalLabel}
                        onChange={(v) => {
                          setTwt({ ...f.twt, minIntervalMs: Number(v) });
                        }}
                      />
                    </Field>
                    <Field
                      id={id(f, 'twtWake')}
                      label={tx('wifi-driver', 'twt.wake.label')}
                      {...explain(tx('wifi-driver', 'twt.wake.hint'), [driver('min_wake')])}
                    >
                      <Choice
                        id={id(f, 'twtWake')}
                        value={f.twt.minWake}
                        choices={twtChoices(TWT_MIN_WAKES, f.twt.minWake)}
                        label={twtWakeLabel}
                        onChange={(v) => {
                          setTwt({ ...f.twt, minWake: Number(v) });
                        }}
                      />
                    </Field>
                    <Field
                      id={id(f, 'twtFlows')}
                      label={tx('wifi-driver', 'twt.flows.label')}
                      {...explain(tx('wifi-driver', 'twt.flows.hint'), [driver('flows')])}
                    >
                      <Choice
                        id={id(f, 'twtFlows')}
                        value={f.twt.flows}
                        choices={twtChoices(TWT_FLOWS, f.twt.flows)}
                        label={String}
                        onChange={(v) => {
                          setTwt({ ...f.twt, flows: Number(v) });
                        }}
                      />
                    </Field>
                    <Field
                      id={id(f, 'twtStaFlows')}
                      label={tx('wifi-driver', 'twt.staFlows.label')}
                      {...explain(tx('wifi-driver', 'twt.flows.hint'), [driver('sta_flows')])}
                    >
                      <Choice
                        id={id(f, 'twtStaFlows')}
                        value={f.twt.staFlows}
                        choices={twtChoices(TWT_STA_FLOWS, f.twt.staFlows)}
                        label={String}
                        onChange={(v) => {
                          setTwt({ ...f.twt, staFlows: Number(v) });
                        }}
                      />
                    </Field>
                    <Field
                      id={id(f, 'twtTrigger')}
                      label={tx('wifi-driver', 'twt.trigger.label')}
                      {...explain(twtTriggerHint(f.twt.trigger), [driver('trigger')])}
                    >
                      <Choice
                        id={id(f, 'twtTrigger')}
                        value={f.twt.trigger}
                        choices={Object.keys(TWT_TRIGGER_LABELS) as TwtTrigger[]}
                        label={(t) => TWT_TRIGGER_LABELS[t]}
                        onChange={(v) => {
                          setTwt({ ...f.twt, trigger: v as TwtTrigger });
                        }}
                      />
                    </Field>
                  </>
                )}
              </>
            );
          }}
        </BandColumns>
        <NowSection id="twt-now" title={tx('wifi-driver', 'twt.now')}>
          <TwtLive />
        </NowSection>
      </CardContent>
    </Card>
  );
}

const sprWhatText = (): string => tx('wifi-driver', 'sections.sendsWhileANeighbouringNetworkIsHeard');

export function SharingSection({ forms, options, set }: SectionProps): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('wifi-driver', 'sharing.title')} description={tx('wifi-driver', 'sharing.description')} />
      <CardContent>
        <BandColumns topic="sharing" forms={forms}>
          {(f) => {
            if (!wifi6(f)) return <NeedsWifi6 />;
            const now = options[f.radio]?.spr;
            const modes = sprModes((now?.mode ?? null) !== null);
            const radio = `wireless.${f.radio}`;
            return (
              <>
                <Field
                  id={id(f, 'spr')}
                  label={tx('wifi-driver', 'spr.label')}
                  {...explain(`${sprHint(f.spr.mode)} ${sprWhatText()}`, [
                    `${radio}.he_spr_sr_control`,
                    `${radio}.he_spr_non_srg_obss_pd_max_offset`,
                    `milkflint.wifi.${sprOption(f.band)}`,
                  ])}
                >
                  <Select
                    value={f.spr.mode}
                    onValueChange={(v) => {
                      set(f)('spr', { ...f.spr, mode: v as SprMode });
                    }}
                  >
                    <SelectTrigger id={id(f, 'spr')}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {modes.map((m) => (
                        <SelectItem key={m} value={m}>
                          {SPR_MODE_LABELS[m]}
                        </SelectItem>
                      ))}
                      {!modes.includes(f.spr.mode as SprMode) && (
                        <SelectItem value={f.spr.mode}>
                          {f.spr.mode === 'custom'
                            ? tx('wifi-driver', 'customElsewhere')
                            : tx('wifi-driver', 'sections.thisDriverCant', { value: SPR_MODE_LABELS[f.spr.mode] })}
                        </SelectItem>
                      )}
                    </SelectContent>
                  </Select>
                  {sprNow(now) !== '' && <p className="text-xs text-muted-foreground">{sprNow(now)}</p>}
                </Field>
                {(f.spr.mode === 'devices' || f.spr.mode === 'fixed') && (
                  <Field
                    id={id(f, 'sprThreshold')}
                    label={tx('wifi-driver', 'spr.threshold.label')}
                    {...explain(tx('wifi-driver', 'spr.threshold.hint'), [`${radio}.he_spr_non_srg_obss_pd_max_offset`])}
                  >
                    <Choice
                      id={id(f, 'sprThreshold')}
                      value={f.spr.threshold}
                      choices={[
                        ...SPR_THRESHOLDS,
                        ...((SPR_THRESHOLDS as readonly number[]).includes(f.spr.threshold) ? [] : [f.spr.threshold]),
                      ]}
                      label={sprThresholdLabel}
                      onChange={(v) => {
                        set(f)('spr', { ...f.spr, threshold: Number(v) });
                      }}
                    />
                  </Field>
                )}
                <Field
                  id={id(f, 'holdBack')}
                  label={tx('wifi-driver', 'holdBack.label')}
                  {...explain(
                    tx('wifi-driver', 'sections.itIsTheMUEDCATimerThe', {
                      value: holdBackChoiceHint(f.holdBack),
                      HOLD_BACK_WHAT: holdBackWhatText(),
                    }),
                    HOLD_BACK_OPTIONS.map((o) => `${radio}.${o}`),
                  )}
                >
                  <Choice
                    id={id(f, 'holdBack')}
                    value={f.holdBack}
                    choices={holdBackChoices(f.holdBack)}
                    label={(h) => HOLD_BACK_LABELS[h]}
                    onChange={(v) => {
                      set(f)('holdBack', v as HoldBack);
                    }}
                  />
                </Field>
              </>
            );
          }}
        </BandColumns>
      </CardContent>
    </Card>
  );
}

export function MuruSection({ forms, options, set }: SectionProps): ReactElement {
  return (
    <Card>
      <CardHeading title={tx('wifi-driver', 'muru.title')} description={tx('wifi-driver', 'muru.description')} />
      <CardContent>
        <BandColumns topic="muru" forms={forms}>
          {(f) => {
            if (!['VHT', 'HE', 'EHT'].includes(f.modePrefix)) {
              return (
                <NotHere>
                  {tx('wifi-driver', 'sections.needsWiFi5OrNewerThis')}{' '}
                  <Link {...pageLink('wifi')} className="font-medium link">
                    {tx('wifi-driver', 'bandColumns.changeItOnNetworksRadios')}
                  </Link>
                  .
                </NotHere>
              );
            }
            const hasWifi6 = wifi6(f);
            const muMimo = f.beamforming && f.muMimo;
            const mimoDlStatus = muMimo ? undefined : tx('wifi-driver', 'muru.mimoDl.status');
            const now = muruNow(options[f.radio]?.muru, { wifi6: hasWifi6, muMimo });
            const opt = (name: MuruFlag): string => `milkflint.wifi.${muruOption(f.band, name)}`;
            const setMuru = (muru: RadioForm['muru']): void => {
              set(f)('muru', muru);
            };
            const nowLine = now !== '' && <p className="text-xs text-muted-foreground">{now}</p>;
            if (!hasWifi6) {
              // Wi-Fi 5 has no OFDMA and no uplink MU-MIMO: downlink MU-MIMO is the one switch
              return (
                <Field
                  id={id(f, 'muruOn')}
                  label={tx('wifi-driver', 'muru.mimoDl.label')}
                  status={mimoDlStatus}
                  {...explain(tx('wifi-driver', 'muru.mimoDl.hintWifi5'), [opt('mimo_dl')])}
                >
                  <Switch
                    id={id(f, 'muruOn')}
                    checked={f.muru.mimoDl}
                    onCheckedChange={(v) => {
                      setMuru(muruWithMaster(v));
                    }}
                  />
                  {nowLine}
                </Field>
              );
            }
            const masterOn = muruEnabled(f.muru);
            return (
              <>
                <Field
                  id={id(f, 'muruOn')}
                  label={tx('wifi-driver', 'muru.master.label')}
                  {...explain(tx('wifi-driver', 'muru.master.hint'), [`milkflint.wifi.muru_${f.band}_*`])}
                >
                  <Switch
                    id={id(f, 'muruOn')}
                    checked={masterOn}
                    onCheckedChange={(v) => {
                      setMuru(muruWithMaster(v));
                    }}
                  />
                  {nowLine}
                </Field>
                {masterOn && (
                  <>
                    <div className="flex flex-col border-l-2 border-border/60 py-2.5 pl-3">
                      <p className="pb-1 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
                        {tx('wifi-driver', 'muru.download')}
                      </p>
                      <div className="divide-y">
                        <Field
                          id={id(f, 'muruMimoDl')}
                          label={tx('wifi-driver', 'muru.mimoDl.label')}
                          status={mimoDlStatus}
                          {...explain(tx('wifi-driver', 'muru.mimoDl.hint'), [opt('mimo_dl')])}
                        >
                          <Switch
                            id={id(f, 'muruMimoDl')}
                            checked={f.muru.mimoDl}
                            onCheckedChange={(v) => {
                              setMuru({ ...f.muru, mimoDl: v });
                            }}
                          />
                        </Field>
                        <Field
                          id={id(f, 'muruOfdmaDl')}
                          label={tx('wifi-driver', 'muru.ofdmaDl.label')}
                          {...explain(tx('wifi-driver', 'muru.ofdmaDl.hint'), [opt('ofdma_dl')])}
                        >
                          <Switch
                            id={id(f, 'muruOfdmaDl')}
                            checked={f.muru.ofdmaDl}
                            onCheckedChange={(v) => {
                              setMuru({ ...f.muru, ofdmaDl: v });
                            }}
                          />
                        </Field>
                      </div>
                    </div>
                    <div className="flex flex-col border-l-2 border-border/60 py-2.5 pl-3">
                      <p className="pb-1 text-xs font-semibold tracking-wide text-muted-foreground uppercase">
                        {tx('wifi-driver', 'muru.upload')}
                      </p>
                      <Note tone="warning" icon={<TriangleAlertIcon />} className="my-2">
                        {tx('wifi-driver', 'muru.uploadWarning')}
                      </Note>
                      <div className="divide-y">
                        <Field
                          id={id(f, 'muruMimoUl')}
                          label={tx('wifi-driver', 'muru.mimoUl.label')}
                          {...explain(tx('wifi-driver', 'muru.mimoUl.hint'), [opt('mimo_ul')])}
                        >
                          <Switch
                            id={id(f, 'muruMimoUl')}
                            checked={f.muru.mimoUl}
                            onCheckedChange={(v) => {
                              setMuru({ ...f.muru, mimoUl: v });
                            }}
                          />
                        </Field>
                        <Field
                          id={id(f, 'muruOfdmaUl')}
                          label={tx('wifi-driver', 'muru.ofdmaUl.label')}
                          {...explain(tx('wifi-driver', 'muru.ofdmaUl.hint'), [opt('ofdma_ul')])}
                        >
                          <Switch
                            id={id(f, 'muruOfdmaUl')}
                            checked={f.muru.ofdmaUl}
                            onCheckedChange={(v) => {
                              setMuru({ ...f.muru, ofdmaUl: v });
                            }}
                          />
                        </Field>
                      </div>
                    </div>
                  </>
                )}
              </>
            );
          }}
        </BandColumns>
      </CardContent>
    </Card>
  );
}

export function GroupSection({ forms, set, dirty }: Omit<SectionProps, 'options'> & { dirty: boolean }): ReactElement {
  const entry = usePriorityEntry();
  const sub = useSubPath();
  const router = useRouterMode() === 'router';
  const target = entry?.kind === 'wifi' ? forms.find((f) => f.iface === entry.iface)?.radio : undefined;
  useEffect(() => {
    if (sub !== 'priorities') return;
    const field = target === undefined ? null : document.getElementById(target + '-qosMap');
    const el = field ?? document.getElementById('wifi-priority-maps');
    el?.focus({ preventScroll: true });
    el?.scrollIntoView({ block: 'center' });
  }, [sub, target]);
  return (
    <Card id="wifi-priority-maps" tabIndex={-1}>
      <CardHeading title={tx('wifi-driver', 'group.title')} description={tx('wifi-driver', 'group.description')} />
      <CardContent>
        <BandColumns topic="group" forms={forms}>
          {(f) => {
            if (f.iface === undefined) return <NoNetwork />;
            const iface = `wireless.${f.iface}`;
            const choice = qosMapChoice(f.qosMap);
            return (
              <>
                <Field
                  id={id(f, 'multicast')}
                  label={tx('wifi-driver', 'multicast.label')}
                  {...explain(tx('wifi-driver', 'multicast.hint'), [`${iface}.multicast_to_unicast`])}
                >
                  <Switch
                    id={id(f, 'multicast')}
                    checked={f.multicastToUnicast}
                    onCheckedChange={(v) => {
                      set(f)('multicastToUnicast', v);
                    }}
                  />
                </Field>
                <Field
                  id={id(f, 'qosMap')}
                  label={tx('wifi-driver', 'qosMap.label')}
                  {...explain(qosMapHint(choice), [`${iface}.qos_map_set`])}
                >
                  <Select
                    value={choice}
                    onValueChange={(v) => {
                      set(f)('qosMap', v === 'custom' ? f.qosMap : (qosMapValue(v as 'edge' | 'openwrt') ?? ''));
                    }}
                  >
                    <SelectTrigger id={id(f, 'qosMap')}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="edge">{tx('wifi-driver', 'qosMap.edge')}</SelectItem>
                      <SelectItem value="openwrt">{tx('wifi-driver', 'qosMap.openwrt')}</SelectItem>
                      {choice === 'custom' && <SelectItem value="custom">{tx('wifi-driver', 'customElsewhere')}</SelectItem>}
                    </SelectContent>
                  </Select>
                </Field>
                {router && f.enabled && (
                  <div className="py-2">
                    <PriorityShortcut
                      entry={{ kind: 'wifi', iface: f.iface }}
                      dirty={dirty}
                      label={tx('wifi-driver', 'sections.compareTrafficPriorities')}
                    />
                  </div>
                )}
              </>
            );
          }}
        </BandColumns>
      </CardContent>
    </Card>
  );
}
