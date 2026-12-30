import { formatLocale } from '@/i18n/intl';
import { priorityLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { evaluate } from '@tanstack/react-form';
import { TriangleAlertIcon } from 'lucide-react';
import { memo, type ReactElement, use, useId, useMemo, useState } from 'react';
import { Note } from '@/components/note';
import { ChoiceCards } from '@/components/page-kit';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { isMac } from '@/lib/schemas';
import type { Conn } from '../lan/connections-api';
import { type PriorityData, type PriorityForm, priorityFormSchema, severalIssue } from './model';
import {
  type DeviceIndex,
  type Proposed,
  type presetIndex,
  type Source,
  matchOf,
  possibleMatches,
  reviewRules,
  ruleFromConnection,
  sourceLabel,
  sourceOf,
} from './priority-candidates';
import { classNames } from '../sqm/priority-classes';
import { devicePolicy, sourceNetwork } from './priority-context';
import { deviceKey } from './priority-devices';
import { MapContext } from './priority-map-context';
import { markingLabel, priorityMap, wifiPriority } from './priority-match';
import { type AppPreset, type PriorityRule, type Service, expandPreset, portSummary, priorities } from './priority-presets';
import { ExistingMark, PolicyLink, TrafficFields } from './priority-service';
import { connectionProblem } from './priority-eligibility';
import { Accuracy } from './preset-menu';
import { descriptionFor } from './preset-catalogue';

export interface Review {
  source: Source;
  proposed?: Proposed;
  preset?: AppPreset;
}
type Priority = Service['priority'];
const guidance: Record<Priority, string> = {
  get voice(): string {
    return tx('priorities', 'priorityRuleReview.callsAndAudio');
  },
  get gaming(): string {
    return tx('priorities', 'priorityRuleReview.realTimeGameplay');
  },
  get video(): string {
    return tx('priorities', 'priorityRuleReview.videoStreams');
  },
  get normal(): string {
    return tx('priorities', 'priorityRuleReview.keepOrResetToNormal');
  },
  get background(): string {
    return tx('priorities', 'priorityRuleReview.transfersAndBackups');
  },
};

function effect(service: Service) {
  if (service.preset === true) return tx('priorities', 'priorityRuleReview.unmarkedOnMainLANAfterTrust');
  if (service.matchDscp === undefined) return tx('priorities', 'priorityRuleReview.replaceAnyIncomingMark');
  if (service.matchDscp === 0)
    return service.priority === 'normal'
      ? tx('priorities', 'priorityRuleReview.keepUnmarkedTrafficNormalBeforeDetection')
      : tx('priorities', 'priorityRuleReview.unmarkedOnly');
  return tx('priorities', 'priorityRuleReview.replaceOnly', { mark: markingLabel(service.matchDscp) });
}

function Expected({ rule }: { rule: PriorityRule }): ReactElement {
  const { maps, ethernet } = use(MapContext);
  const { code, dscp, tin } = priorityMap[rule.priority];
  return (
    <div className="grid gap-1 py-2">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p className="font-medium">
          {priorityLabel(rule.priority)} · {code} ({dscp})
        </p>
        <p className="text-xs text-muted-foreground">{effect(rule)}</p>
      </div>
      <p className="tabular">
        {rule.protocol.toUpperCase()} · {portSummary(rule)} ·{' '}
        {rule.subnet === '' ? tx('priorities', 'priorityRuleReview.anyServer') : rule.subnet}
      </p>
      <p className="text-xs text-muted-foreground">
        <T
          ns="priorities"
          k="priorityRuleReview.internet"
          values={{
            value: classNames[tin],
            value2: ethernet
              ? tx('priorities', 'priorityOverview.ethernetHasNoWiFiCategory')
              : ((maps?.length ?? 0) > 0 ? 'Wi-Fi' : tx('priorities', 'priorityOrder.wiFiDefault')) +
                ' · ' +
                wifiPriority(rule.priority, maps),
          }}
        />
      </p>
    </div>
  );
}

interface ReviewProps {
  review: Review;
  clues: ReturnType<typeof presetIndex>;
  values: PriorityForm;
  data: PriorityData;
  index: DeviceIndex;
  rows: Conn[];
  loading: boolean;
  saving: boolean;
  update: (next: Review) => void;
  add: (rules: PriorityRule[], position?: number) => void;
  earlier: (index: number) => void;
}

// Gaming presets run on the main LAN's chain only (priorities/nft.rs). For
// a device on a guest or VLAN network the same services go in as explicit
// rules for unmarked traffic, which every covered network runs.
function explicit(preset: AppPreset): AppPreset {
  return {
    ...preset,
    services: preset.services.map((service) => {
      if (service.preset !== true) return service;
      const rest = { ...service, matchDscp: 0 };
      delete rest.preset;
      return rest;
    }),
  };
}

function preview(review: Review, index: DeviceIndex, data: PriorityData, values: PriorityForm, guest: boolean) {
  const { proposed, source } = review;
  const preset = review.preset && guest ? explicit(review.preset) : review.preset;
  if (preset) {
    const expanded = expandPreset(preset, [source.key], values.rules);
    if (expanded.value) return { rules: expanded.value, error: undefined };
    const existing = expandPreset(preset, [source.key], []);
    return { rules: existing.value ?? [], error: expanded.error };
  }
  if (proposed) {
    const result = ruleFromConnection(proposed, index, data.context);
    return { rules: result.value ? [result.value] : [], error: result.error };
  }
  return { rules: [], error: tx('priorities', 'priorityRuleReview.selectAServiceFirst') };
}

export const RuleReview = memo(function RuleReview({
  review,
  clues,
  values,
  data,
  index,
  rows,
  loading,
  saving,
  update,
  add,
  earlier,
}: ReviewProps): ReactElement {
  const id = useId();
  const { proposed: draft, preset, source } = review;
  const c = draft?.connection;
  const alternatives = useMemo(
    () =>
      c
        ? clues(c)
            .filter((h) => h.reason !== 'Remote port only')
            .slice(0, 3)
        : [],
    [c, clues],
  );
  const [override, confirm] = useState(false);
  const [confirmedIp, confirmIp] = useState(false);
  const [first, place] = useState(false);
  const mac = isMac(source.key);
  const { context } = data;
  // where the device is, by the address in the connection, else by every address it has
  const owners = useMemo(() => (c ? [c.owner] : source.ips), [c, source.ips]);
  const guest = owners.length > 0 && owners.every((ip) => sourceNetwork(ip, context)?.main === false);
  const skipped = useMemo(() => {
    const frame = mac ? source.key : index.names.get(deviceKey(owners[0] ?? ''))?.mac;
    return devicePolicy(owners, frame, context);
  }, [owners, mac, source.key, index, context]);
  const listed = values.trustExceptions.some((e) => deviceKey(e) === source.key || source.ips.includes(deviceKey(e)));
  // trust is the main LAN's: there a device's own marks are cleared after the explicit rules have run
  const marksIgnored = !guest && values.trustDevices === listed;
  const { rules, error } = useMemo(() => preview(review, index, data, values, guest), [review, index, data, values, guest]);
  const ignores = !values.trustDevices || values.trustExceptions.length > 0;
  const order = useMemo(() => reviewRules(values.rules, rules, ignores, index), [values.rules, rules, ignores, index]);
  const count = useMemo(() => possibleMatches(rows, rules, index, data.context), [rows, rules, index, data.context]);
  const position = first && order.before ? order.earlier : undefined;
  const previous = order.duplicate >= 0 ? order.duplicate : (order.earlier ?? (order.same >= 0 ? order.same : undefined));
  const needsOverride = rules.some((r) => r.preset !== true && r.matchDscp !== 0);
  const current = c ? sourceOf(c.owner, index) : undefined;
  const changed = current !== undefined && current.key !== source.key;
  const ambiguous = source.ips.some((ip) => index.ambiguous.has(deviceKey(ip)));
  const stalePreset = preset !== undefined && source.ips.some((ip) => sourceOf(ip, index).key !== source.key);
  const unavailable = c && connectionProblem(c, data.context);
  const schema = useMemo(() => priorityFormSchema(data), [data]);
  const next = useMemo(() => {
    const result = [...values.rules];
    result.splice(position ?? result.length, 0, ...rules);
    return schema.safeParse({ ...values, rules: result, custom: true });
  }, [schema, values, rules, position]);
  const problem =
    data.sqm.loadIssue ??
    data.sqm.priorities.issue ??
    severalIssue(data.sqm, { automatic: values.automatic, custom: true }) ??
    unavailable ??
    error ??
    order.problem ??
    next.error?.issues[0]?.message;
  const canAdd =
    problem === undefined &&
    !saving &&
    !loading &&
    !changed &&
    !stalePreset &&
    (!ambiguous || confirmedIp) &&
    rules.length > 0 &&
    (!needsOverride || override) &&
    (order.earlier === undefined || position !== undefined);
  const edit = (patch: Partial<Proposed>) => {
    if (!draft) return;
    if (Object.keys(patch).some((key) => key !== 'name')) {
      confirm(false);
      place(false);
    }
    update({ source, proposed: { ...draft, ...patch } });
  };
  // The connection's match as the standard editor's fields see it.
  const service: Service = { priority: draft?.priority ?? 'normal', protocol: 'tcp', ports: '', subnet: '', ...draft?.match };
  const adjust = (patch: Partial<Service>) => {
    if (!draft) return;
    const { protocol, ports, subnet, sourcePorts, matchDscp } = { ...draft.match, ...patch };
    edit({ match: { protocol, ports, subnet, sourcePorts, matchDscp } });
  };
  const scope =
    !draft || !c ? 'host' : draft.match.subnet === '' ? 'any' : draft.match.subnet === matchOf(c).subnet ? 'host' : 'range';
  const resumed = values.rules.filter((r) => r.enabled).length;
  return (
    <>
      {draft && c && !preset && (
        <>
          <section className="grid gap-1">
            <h3 className="font-semibold">
              <T
                ns="priorities"
                k="priorityRuleReview.toOnPort"
                values={{ label: sourceLabel(source), value: c.l4.toUpperCase(), remote: c.remote, rport: c.rport }}
              />
            </h3>
            <p className="text-xs text-muted-foreground">
              <T
                ns="priorities"
                k="priorityRuleReview.snapshot"
                values={{
                  value: new Date(draft.at).toLocaleTimeString(formatLocale()),
                  owner: c.owner,
                  value2: c.l3 === 'ipv6' ? 'IPv6' : 'IPv4',
                }}
              />
            </p>
            <p>
              <T
                ns="priorities"
                k="priorityRuleReview.forTrafficFromThisDeviceTo"
                values={{
                  value:
                    draft.priority !== undefined
                      ? tx('priorities', 'priorityRuleReview.applyPriority', { priority: priorityLabel(draft.priority) })
                      : tx('priorities', 'priorityRuleReview.chooseAPriority'),
                  value2: draft.match.matchDscp === 0 ? tx('priorities', 'priorityRuleReview.unmarked') : '',
                  value3:
                    scope === 'host'
                      ? tx('priorities', 'priorityRuleReview.thisServerOnly')
                      : scope === 'any'
                        ? tx('priorities', 'priorityRuleReview.anyServer2')
                        : draft.match.subnet,
                  value4:
                    scope === 'host' || draft.match.ports === ''
                      ? ''
                      : tx('priorities', 'priorityRuleReview.onPort') + draft.match.ports,
                }}
              />
            </p>
          </section>
          <div className="[&_[role=radio]]:gap-0.5 [&_[role=radio]]:px-3 [&_[role=radio]]:py-2.5 [&>[role=radiogroup]]:gap-2">
            <ChoiceCards<Priority | ''>
              label={tx('priorities', 'priorityRuleReview.chooseAPriority')}
              value={draft.priority ?? ''}
              columns={2}
              options={priorities.map((key) => ({
                value: key,
                label: priorityLabel(key),
                hint:
                  key !== 'gaming' || draft.match.protocol === 'udp'
                    ? guidance[key]
                    : c.l4 === 'udp'
                      ? tx('priorities', 'priorityRuleReview.needsUDPSetTheProtocolBackTo')
                      : tx('priorities', 'priorityRuleReview.needsUDPThisIsATCPConnection'),
                disabled: key === 'gaming' && draft.match.protocol !== 'udp',
              }))}
              onChange={(priority) => {
                if (priority !== '') edit({ priority });
              }}
            />
          </div>
          {c.rport === 443 && (
            <p className="text-xs text-warning">
              <T
                ns="priorities"
                k="priorityRuleReview.sharedPortFromOtherAppsMayMatch"
                values={{ value: c.l4 === 'udp' ? 'QUIC' : tx('priorities', 'priorityFinder.encryptedWebTraffic') }}
              />
            </p>
          )}
          <p className="text-xs">
            {scope === 'any'
              ? tx('priorities', 'priorityRuleReview.otherAppsAndServersOnThisPort') +
                (mac ? tx('priorities', 'priorityRuleReview.thisIncludesBothIPv4AndIPv6') : '')
              : scope === 'host'
                ? tx('priorities', 'priorityRuleReview.aNewServerAddressNeedsANew')
                : tx('priorities', 'priorityRuleReview.serversIn') +
                  draft.match.subnet +
                  tx('priorities', 'priorityRuleReview.areIncluded')}
          </p>
          <details>
            <summary className="cursor-pointer py-2 font-medium hover:text-primary">
              {tx('priorities', 'priorityRuleReview.adjustMatch')}
            </summary>
            <div className="grid gap-3 py-2 sm:grid-cols-2 [&>button]:sm:col-span-2 [&>p]:sm:col-span-2">
              {/* the rule row's own fields, filled in from the connection */}
              <TrafficFields service={service} change={adjust} idPrefix={id + '-match'} />
              <ExistingMark explicit service={service} change={adjust} />
              <p className="text-xs text-muted-foreground">
                {tx('priorities', 'priorityRuleReview.blankFieldsMatchAnything')}
                {c.lport !== null && (
                  <>
                    <T ns="priorities" k="priorityRuleReview.leaveClientPortBlankUnlessTheApp" values={{ lport: c.lport }} />
                  </>
                )}
              </p>
              {!evaluate(draft.match, matchOf(c)) && (
                <Button
                  type="button"
                  variant="link"
                  className="justify-self-start"
                  onClick={() => {
                    edit({ match: matchOf(c) });
                  }}
                >
                  {tx('priorities', 'priorityRuleReview.resetToThisConnection')}
                </Button>
              )}
              {alternatives.length > 0 && (
                <>
                  <p className="text-xs">{tx('priorities', 'priorityRuleReview.thesePresetServicesMatchTheEndpointA')}</p>
                  {alternatives.map(({ preset: item }) => (
                    <Button
                      type="button"
                      key={(descriptionFor(item) ? 'built-in-' : 'personal-') + item.name}
                      variant="link"
                      className="h-auto max-w-full justify-self-start text-left whitespace-normal"
                      onClick={() => {
                        confirm(false);
                        place(false);
                        update({ source, proposed: draft, preset: item });
                      }}
                    >
                      <T
                        ns="priorities"
                        k="priorityRuleReview.reviewInstead"
                        values={{
                          name: descriptionFor(item)?.name ?? item.name,
                          value: descriptionFor(item) ? '' : tx('priorities', 'priorityFinder.personal'),
                        }}
                      />
                    </Button>
                  ))}
                </>
              )}
              {draft.priority === 'normal' && (
                <p className="text-xs">{tx('priorities', 'priorityRuleReview.unmarkedOnlyKeepsThesePacketsNormalBefore')}</p>
              )}
            </div>
          </details>
          <label htmlFor={id} className="grid gap-1">
            {tx('priorities', 'priorityRuleReview.ruleName')}
            <Input
              id={id}
              value={draft.name}
              maxLength={64}
              onChange={(e) => {
                edit({ name: e.target.value });
              }}
            />
          </label>
        </>
      )}
      {preset && (
        <div className="grid gap-2">
          <h3 className="font-semibold">
            {descriptionFor(preset)?.name ?? preset.name} · {sourceLabel(source)}
          </h3>
          <Accuracy item={preset} />
          <p>{tx('priorities', 'priorityRuleReview.thePresetsFullServiceRangesCanMatch')}</p>
          {draft && (
            <Button
              variant="link"
              className="min-h-11"
              type="button"
              onClick={() => {
                edit({});
              }}
            >
              {tx('priorities', 'priorityRuleReview.returnToThisConnection')}
            </Button>
          )}
        </div>
      )}
      <section className="grid gap-1 border-t pt-3">
        <h3 className="font-semibold">{tx('priorities', 'priorityRuleReview.whatThisWillMatch')}</h3>
        <p>
          {tx('priorities', 'priorityRuleReview.source')} <span className="font-mono text-xs">{source.key}</span>
        </p>
        {!mac && <p className="text-xs text-warning">{tx('priorities', 'priorityRuleReview.thisRuleFollowsTheIPAddressEven')}</p>}
        {c && (
          <p className="text-xs text-muted-foreground">
            {tx('priorities', 'priorityRuleReview.thisConnectionsOriginalMarkIsUnknown')}
          </p>
        )}
        {ambiguous && (
          <label className="flex gap-2 py-2 font-medium">
            <input
              type="checkbox"
              checked={confirmedIp}
              onChange={(e) => {
                confirmIp(e.target.checked);
              }}
            />
            {tx('priorities', 'priorityRuleReview.moreThanOneDeviceUsesThisAddress')}
          </label>
        )}
        {stalePreset && <p role="alert">{tx('priorities', 'priorityRuleReview.theDeviceLinkedToThisAddressChanged')}</p>}
        {changed && (
          <div>
            <p role="alert">{tx('priorities', 'priorityRuleReview.theDeviceLinkedToThisAddressChanged2')}</p>
            <Button
              type="button"
              variant="link"
              className="h-auto whitespace-normal"
              onClick={() => {
                confirm(false);
                place(false);
                confirmIp(false);
                if (draft)
                  update({
                    source: current,
                    proposed: {
                      ...draft,
                      source: current,
                      name: current.label === 'Unknown device' ? draft.name : current.label.slice(0, 64),
                    },
                  });
              }}
            >
              <T
                ns="priorities"
                k="priorityRuleReview.useCurrentOwner"
                values={{ label: sourceLabel(current), key: current.key }}
              />
            </Button>
          </div>
        )}
        <div className="divide-y text-sm">
          {rules.map((rule, i) => (
            <Expected key={i} rule={rule} />
          ))}
        </div>
        {rules.length > 0 && rows.length > 0 && (
          <p className="text-xs">
            <T
              ns="priorities"
              k="priorityRuleReview.possibleScopeOfSampledConnectionsMarksEarlier"
              values={{ count, length: rows.length }}
            />
          </p>
        )}
        <p className="text-xs">
          <T
            ns="priorities"
            k="priorityRuleReview.accessAndSpeedLimitsStayInPlace"
            values={{
              value: rules.some((r) => r.preset !== true)
                ? tx('priorities', 'priorityRuleReview.explicitRulesRunFirstIncludingOnEligible')
                : '',
              value2: rules.some((r) => r.preset === true)
                ? tx('priorities', 'priorityRuleReview.gamingPresetsRunOnTheMainLAN')
                : '',
              value3: skipped === 'unknown' ? tx('priorities', 'priorityRuleReview.vPNOrRoutingPolicyMaySkipThis') : '',
            }}
          />
        </p>
        {guest && review.preset?.services.some((service) => service.preset === true) === true && (
          <p className="text-xs">{tx('priorities', 'priorityRuleReview.thisIsAGuestOrVLANNetwork')}</p>
        )}
        {marksIgnored && rules.some((r) => r.preset !== true && r.matchDscp === 0) && (
          <p className="text-xs">
            <T
              ns="priorities"
              k="priorityRuleReview.markedPacketsMissThisRuleTheRouter"
              values={{ value: draft ? tx('priorities', 'priorityRuleReview.toIncludeThemChooseAnyMarkingUnder') : '' }}
            />
          </p>
        )}
        {skipped !== undefined && skipped !== 'unknown' && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={tx('priorities', 'priorityFinder.aRoutingPolicySkipsThisDevice')}
          >
            {tx('priorities', 'priorityRuleReview.youCanAddThisRuleButIt')} <PolicyLink page={skipped} />.
          </Note>
        )}
        {needsOverride && (
          <label className="flex gap-2 py-2 font-medium">
            <input
              type="checkbox"
              checked={override}
              onChange={(e) => {
                confirm(e.target.checked);
              }}
            />
            {tx('priorities', 'priorityRuleReview.replaceExistingMarksOnMatchingTraffic')}
          </label>
        )}
      </section>
      {previous !== undefined && (
        <section className="grid justify-items-start gap-2">
          <p className="font-medium">
            {order.duplicate >= 0
              ? tx('priorities', 'priorityRuleReview.existingCopy')
              : order.earlier !== undefined
                ? tx('priorities', 'priorityRuleReview.coveredBy')
                : tx('priorities', 'priorityRuleReview.sameMatchWithADifferentPriority')}{' '}
            {tx('priorities', 'priorityRuleReview.draftRule')}
            {previous + 1} {values.rules[previous]?.enabled === false ? tx('priorities', 'priorityRuleReview.disabled') : ''}
          </p>
          <Button
            type="button"
            variant="link"
            onClick={() => {
              earlier(previous);
            }}
          >
            {tx('priorities', 'priorityRuleReview.reviewEarlierRule')}
          </Button>
          {order.before && order.duplicate < 0 && (
            <label className="flex gap-2">
              <input
                type="checkbox"
                checked={first}
                onChange={(e) => {
                  place(e.target.checked);
                }}
              />
              {tx('priorities', 'priorityRuleReview.placeBeforeItTheNewRuleTakes')}
            </label>
          )}
        </section>
      )}
      <p className="text-xs text-muted-foreground">
        {tx('priorities', 'priorityRuleReview.presetExportsIncludeNamesServerPrefixesAnd')}
      </p>
      {!values.custom && resumed > 0 && (
        <p>
          <T
            ns="priorities"
            k="priorityRuleReview.savingWillResumeEnabledAutomaticStays"
            values={{
              resumed,
              value: tx('priorities', 'presetDialog.ruleWord', { count: resumed }),
              value2: values.automatic ? tx('priorities', 'priorityRuleReview.on') : tx('priorities', 'priorityRuleReview.off'),
            }}
          />
        </p>
      )}
      {problem !== undefined && (draft?.priority !== undefined || preset !== undefined || unavailable !== undefined) && (
        <p role="alert" className="text-destructive">
          {problem}
        </p>
      )}
      <div className="grid justify-items-start gap-2">
        <p className="text-xs">{tx('priorities', 'priorityRuleReview.onlySaveApplyChangesTheRouter')}</p>
        <Button
          type="button"
          disabled={!canAdd}
          className="h-auto min-h-11 max-w-full whitespace-normal"
          onClick={() => {
            if (!canAdd) return;
            const checked = preview(review, index, data, values, guest);
            if (checked.error === undefined && checked.rules.length > 0 && next.success) add(checked.rules, position);
          }}
        >
          {values.custom
            ? tx('priorities', 'priorityRuleReview.addToDraft')
            : tx('priorities', 'presetDialog.turnOnCustomRulesAndAdd')}
        </Button>
      </div>
    </>
  );
});
