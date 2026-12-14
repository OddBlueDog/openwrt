import { evaluate } from '@tanstack/react-form';
import { Link } from '@tanstack/react-router';
import { TriangleAlertIcon } from 'lucide-react';
import { memo, type ReactElement, use, useId, useMemo, useState } from 'react';
import { Note } from '@/components/note';
import { ChoiceCards } from '@/components/page-kit';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { pageLink } from '@/lib/router';
import { isMac } from '@/lib/schemas';
import type { Conn } from '../lan/connections-api';
import { type SqmData, type SqmForm, sqmFormSchema } from './model';
import {
  type DeviceIndex,
  type Proposed,
  type presetIndex,
  type Source,
  matchOf,
  possibleMatches,
  reviewRules,
  ruleFromConnection,
  sourceOf,
} from './priority-candidates';
import { classNames } from './priority-classes';
import { routeSkip, severalIssue, sourceNetwork } from './priority-context';
import { deviceKey } from './priority-devices';
import { MapContext } from './priority-map-context';
import { markingLabel, priorityMap, wifiPriority } from './priority-match';
import { type AppPreset, type PriorityRule, type Service, expandPreset, portSummary, priorities } from './priority-presets';
import { ExistingMark, TrafficFields } from './priority-service';
import { connectionProblem } from './priority-eligibility';
import { Accuracy } from './preset-menu';
import { descriptionFor } from './preset-catalogue';

export interface Review {
  source: Source;
  proposed?: Proposed;
  preset?: AppPreset;
}
type Priority = Service['priority'];
const title = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const guidance: Record<Priority, string> = {
  voice: 'Calls and audio',
  gaming: 'Real-time gameplay',
  video: 'Video streams',
  normal: 'Keep or reset to Normal',
  background: 'Transfers and backups',
};

function effect(service: Service) {
  if (service.preset === true) return 'Unmarked on main LAN after trust';
  if (service.matchDscp === undefined) return 'Replace any incoming mark';
  if (service.matchDscp === 0)
    return service.priority === 'normal' ? 'Keep unmarked traffic Normal before detection' : 'Unmarked only';
  return 'Replace ' + markingLabel(service.matchDscp) + ' only';
}

function Expected({ rule }: { rule: PriorityRule }): ReactElement {
  const { maps, ethernet } = use(MapContext);
  const { code, dscp, tin } = priorityMap[rule.priority];
  return (
    <div className="grid gap-1 py-2">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <p className="font-medium">
          {title(rule.priority)} · {code} ({dscp})
        </p>
        <p className="text-xs text-muted-foreground">{effect(rule)}</p>
      </div>
      <p className="tabular">
        {rule.protocol.toUpperCase()} · {portSummary(rule)} · {rule.subnet === '' ? 'Any server' : rule.subnet}
      </p>
      <p className="text-xs text-muted-foreground">
        Internet · {classNames[tin]} ·{' '}
        {ethernet
          ? 'Ethernet has no Wi-Fi category'
          : ((maps?.length ?? 0) > 0 ? 'Wi-Fi' : 'Wi-Fi default') + ' · ' + wifiPriority(rule.priority, maps)}
      </p>
    </div>
  );
}

interface ReviewProps {
  review: Review;
  clues: ReturnType<typeof presetIndex>;
  values: SqmForm;
  data: SqmData;
  index: DeviceIndex;
  rows: Conn[];
  loading: boolean;
  saving: boolean;
  update: (next: Review) => void;
  setup: (review: Review) => void;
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

function preview(review: Review, index: DeviceIndex, data: SqmData, values: SqmForm, guest: boolean) {
  const { proposed, source } = review;
  const preset = review.preset && guest ? explicit(review.preset) : review.preset;
  if (preset) {
    const expanded = expandPreset(preset, [source.key], values.rules);
    if (expanded.value) return { rules: expanded.value, error: undefined };
    const existing = expandPreset(preset, [source.key], []);
    return { rules: existing.value ?? [], error: expanded.error };
  }
  if (proposed) {
    const result = ruleFromConnection(proposed, index, data.priorityContext);
    return { rules: result.value ? [result.value] : [], error: result.error };
  }
  return { rules: [], error: 'Select a service first.' };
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
  setup,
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
  const context = data.priorityContext;
  // where the device is, by the address in the connection, else by every address it has
  const owners = useMemo(() => (c ? [c.owner] : source.ips), [c, source.ips]);
  const guest = owners.length > 0 && owners.every((ip) => sourceNetwork(ip, context)?.main === false);
  const skipped = useMemo(() => {
    const frame = mac ? source.key : index.names.get(deviceKey(owners[0] ?? ''))?.mac;
    const found = owners.map((ip) => routeSkip(ip, frame, context));
    return found.includes('skipped') ? 'skipped' : found.includes('unknown') ? 'unknown' : undefined;
  }, [owners, mac, source.key, index, context]);
  const listed = values.trustExceptions.some((e) => deviceKey(e) === source.key || source.ips.includes(deviceKey(e)));
  // trust is the main LAN's: there a device's own marks are cleared after the explicit rules have run
  const marksIgnored = !guest && values.trustDevices === listed;
  const { rules, error } = useMemo(() => preview(review, index, data, values, guest), [review, index, data, values, guest]);
  const ignores = !values.trustDevices || values.trustExceptions.length > 0;
  const order = useMemo(() => reviewRules(values.rules, rules, ignores, index), [values.rules, rules, ignores, index]);
  const count = useMemo(
    () => possibleMatches(rows, rules, index, data.priorityContext),
    [rows, rules, index, data.priorityContext],
  );
  const position = first && order.before ? order.earlier : undefined;
  const previous = order.duplicate >= 0 ? order.duplicate : (order.earlier ?? (order.same >= 0 ? order.same : undefined));
  const needsOverride = rules.some((r) => r.preset !== true && r.matchDscp !== 0);
  const current = c ? sourceOf(c.owner, index) : undefined;
  const changed = current !== undefined && current.key !== source.key;
  const ambiguous = source.ips.some((ip) => index.ambiguous.has(deviceKey(ip)));
  const stalePreset = preset !== undefined && source.ips.some((ip) => sourceOf(ip, index).key !== source.key);
  const unavailable = c && connectionProblem(c, data.priorityContext);
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const next = useMemo(() => {
    const result = [...values.rules];
    result.splice(position ?? result.length, 0, ...rules);
    return schema.safeParse({ ...values, rules: result, custom: true });
  }, [schema, values, rules, position]);
  const lineProblem = next.error?.issues.some((issue) =>
    ['downloadMbit', 'uploadMbit', 'rwndClamp', 'multiQueue'].includes(String(issue.path[0])),
  );
  const problem =
    data.priorityContext.loadIssue ??
    data.priorityContext.queueIssue ??
    severalIssue(data.priorityContext, { automatic: values.automatic, custom: true }) ??
    unavailable ??
    error ??
    order.problem ??
    next.error?.issues[0]?.message;
  const canAdd =
    values.enabled &&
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
              {source.label} · {c.l4.toUpperCase()} to {c.remote} on port {c.rport}
            </h3>
            <p className="text-xs text-muted-foreground">
              Snapshot · {new Date(draft.at).toLocaleTimeString()} · {c.owner} · {c.l3 === 'ipv6' ? 'IPv6' : 'IPv4'}
            </p>
            <p>
              {draft.priority !== undefined ? 'Apply ' + title(draft.priority) : 'Choose a priority'} for{' '}
              {draft.match.matchDscp === 0 ? 'unmarked ' : ''}traffic from this device to{' '}
              {scope === 'host' ? 'this server only' : scope === 'any' ? 'any server' : draft.match.subnet}
              {scope === 'host' || draft.match.ports === '' ? '' : ' on port ' + draft.match.ports}.
            </p>
          </section>
          <div className="[&_[role=radio]]:gap-0.5 [&_[role=radio]]:px-3 [&_[role=radio]]:py-2.5 [&>[role=radiogroup]]:gap-2">
            <ChoiceCards<Priority | ''>
              label="Choose a priority"
              value={draft.priority ?? ''}
              columns={2}
              options={priorities.map((key) => ({
                value: key,
                label: title(key),
                hint:
                  key !== 'gaming' || draft.match.protocol === 'udp'
                    ? guidance[key]
                    : c.l4 === 'udp'
                      ? 'Needs UDP. Set the protocol back to UDP under Adjust match.'
                      : 'Needs UDP. This is a TCP connection.',
                disabled: key === 'gaming' && draft.match.protocol !== 'udp',
              }))}
              onChange={(priority) => {
                if (priority !== '') edit({ priority });
              }}
            />
          </div>
          {c.rport === 443 && (
            <p className="text-xs text-warning">
              Shared port · {c.l4 === 'udp' ? 'QUIC' : 'encrypted web traffic'} from other apps may match too.
            </p>
          )}
          <p className="text-xs">
            {scope === 'any'
              ? 'Other apps and servers on this port can match.' + (mac ? ' This includes both IPv4 and IPv6.' : '')
              : scope === 'host'
                ? 'A new server address needs a new rule.'
                : 'Servers in ' + draft.match.subnet + ' are included.'}
          </p>
          <details>
            <summary className="cursor-pointer py-2 font-medium hover:text-primary">Adjust match</summary>
            <div className="grid gap-3 py-2 sm:grid-cols-2 [&>button]:sm:col-span-2 [&>p]:sm:col-span-2">
              {/* the rule row's own fields, filled in from the connection */}
              <TrafficFields service={service} change={adjust} idPrefix={id + '-match'} />
              <ExistingMark explicit service={service} change={adjust} />
              <p className="text-xs text-muted-foreground">
                Blank fields match anything.
                {c.lport !== null && <> Leave client port {c.lport} blank unless the app always uses it.</>}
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
                  Reset to this connection
                </Button>
              )}
              {alternatives.length > 0 && (
                <>
                  <p className="text-xs">These preset services match the endpoint. A port alone can’t identify the app.</p>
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
                      Review {item.name}
                      {descriptionFor(item) ? '' : ' (personal)'} instead
                    </Button>
                  ))}
                </>
              )}
              {draft.priority === 'normal' && (
                <p className="text-xs">
                  Unmarked only keeps these packets Normal before detection. Choosing an existing mark clears it to Normal
                  instead.
                </p>
              )}
            </div>
          </details>
          <label htmlFor={id} className="grid gap-1">
            Rule name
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
            {preset.name} · {source.label}
          </h3>
          <Accuracy item={preset} />
          <p>The preset’s full service ranges can match other servers too.</p>
          {draft && (
            <Button
              variant="link"
              className="min-h-11"
              type="button"
              onClick={() => {
                edit({});
              }}
            >
              Return to this connection
            </Button>
          )}
        </div>
      )}
      <section className="grid gap-1 border-t pt-3">
        <h3 className="font-semibold">What this will match</h3>
        <p>
          Source · <span className="font-mono text-xs">{source.key}</span>
        </p>
        {!mac && <p className="text-xs text-warning">This rule follows the IP address, even if another device takes it.</p>}
        {c && <p className="text-xs text-muted-foreground">This connection’s original mark is unknown.</p>}
        {ambiguous && (
          <label className="flex gap-2 py-2 font-medium">
            <input
              type="checkbox"
              checked={confirmedIp}
              onChange={(e) => {
                confirmIp(e.target.checked);
              }}
            />
            More than one device uses this address. I’ve verified the exact source IP.
          </label>
        )}
        {stalePreset && (
          <p role="alert">The device linked to this address changed. Choose the current device before using this preset.</p>
        )}
        {changed && (
          <div>
            <p role="alert">The device linked to this address changed. Review the source before adding.</p>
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
              Use current owner · {current.label} · {current.key}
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
            Possible scope · {count} of {rows.length} sampled connections. Marks, earlier rules and forwarding can narrow this.
          </p>
        )}
        <p className="text-xs">
          {rules.some((r) => r.preset !== true) ? 'Explicit rules run first, including on eligible guests. ' : ''}
          {rules.some((r) => r.preset === true) ? 'Gaming presets run on the main LAN after explicit rules and trust. ' : ''}
          {skipped === 'unknown' ? 'VPN or routing policy may skip this device. ' : ''}Access and speed limits stay in place.
        </p>
        {guest && review.preset?.services.some((service) => service.preset === true) === true && (
          <p className="text-xs">
            This is a guest or VLAN network, where gaming presets don’t run. We’ll add explicit rules for unmarked traffic.
          </p>
        )}
        {marksIgnored && rules.some((r) => r.preset !== true && r.matchDscp === 0) && (
          <p className="text-xs">
            Marked packets miss this rule. The router clears their marks afterwards, so they go out as Normal.
            {draft ? ' To include them, choose Any marking under Adjust match.' : ''}
          </p>
        )}
        {skipped === 'skipped' && (
          <Note tone="warning" icon={<TriangleAlertIcon />} title="A routing policy skips this device">
            You can add this rule, but it won’t match while the policy names this device, even for direct traffic. Check{' '}
            <Link className="link" {...pageLink('vpn-client')}>
              Send through a VPN
            </Link>
            .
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
            Replace existing marks on matching traffic
          </label>
        )}
      </section>
      {previous !== undefined && (
        <section className="grid justify-items-start gap-2">
          <p className="font-medium">
            {order.duplicate >= 0
              ? 'Existing copy'
              : order.earlier !== undefined
                ? 'Covered by'
                : 'Same match with a different priority'}{' '}
            · draft rule #{previous + 1} {values.rules[previous]?.enabled === false ? '(disabled)' : ''}
          </p>
          <Button
            type="button"
            variant="link"
            onClick={() => {
              earlier(previous);
            }}
          >
            Review earlier rule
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
              Place before it. The new rule takes precedence.
            </label>
          )}
        </section>
      )}
      <p className="text-xs text-muted-foreground">
        Preset exports include names, server prefixes and ports. Avoid personal details.
      </p>
      {!values.custom && resumed > 0 && (
        <p>
          Saving will resume {resumed} enabled {resumed === 1 ? 'rule' : 'rules'}. Automatic stays{' '}
          {values.automatic ? 'on' : 'off'}.
        </p>
      )}
      {problem !== undefined && (draft?.priority !== undefined || preset !== undefined || unavailable !== undefined) && (
        <p role="alert" className="text-destructive">
          {problem}
        </p>
      )}
      {!values.enabled || lineProblem === true ? (
        <div className="grid justify-items-start gap-2">
          <p>Check your line speeds and turn Smart Queue on. Return to Traffic priorities to continue this review.</p>
          <Button
            type="button"
            onClick={() => {
              setup(review);
            }}
          >
            Set up your line
          </Button>
        </div>
      ) : (
        <div className="grid justify-items-start gap-2">
          <p className="text-xs">Only Save &amp; apply changes the router.</p>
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
            {values.custom ? 'Add to draft' : 'Turn on custom rules and add'}
          </Button>
        </div>
      )}
    </>
  );
});
