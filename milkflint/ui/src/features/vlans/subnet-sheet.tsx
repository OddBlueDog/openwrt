import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A subnet's editor, for one made here: what it's for (while it's new), its
// name, then the ports devices plug into across the whole width (and a
// switch or access point on a tagged port), and under them two columns: its
// own Wi-Fi, and what it may reach, its speed limit and its addresses,
// folded away (they start right by themselves). Saving writes
// the network and its VLAN together, as OpenWrt lays a network out, so
// LuCI shows each part.
import { Link } from '@tanstack/react-router';
import { InfoIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorDialog } from '@/components/editor-sheet';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { ChoiceCards, type ChoiceOption } from '@/components/page-kit';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { type Change, str } from '@/lib/api/uci';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { ExtraId } from '../networks';
import { isGuestNetwork } from '../wifi-guest/guest';
import { namesLeadingTo } from '../ppsk/model';
import { SubnetPasswords } from '../ppsk/subnet-passwords';
import { JoinButton } from '../wifi-guest/join-button';
import { bandLabel } from '../wifi-guest/model';
import { BandsField, CredsFields } from '../wifi-guest/creds-fields';
import { type NetStandard, NET_STANDARDS, standardLabel } from '../wifi/net-standard';
import type { PortLink } from './api';
import { netKey, vlanOf } from './bridge';
import { DiscoveryFields } from './discovery-fields';
import { freeVid, pluggedPorts, rangesBesides, taggedPorts, type VlanData, type VlanForm, vlanName } from './model';
import { kindIcons } from './kind-icons';
import { PortPicker } from './port-picker';
import { SaveNote, SheetActions, SheetStatus } from './sheet-parts';
import { SpeedFields } from './speed-fields';
import { networkText, wifiNames } from './subnets';
import { TrunkFields } from './trunk-fields';
import { useVlanSheet } from './use-vlan-sheet';
import {
  addressSummary,
  freeAddress,
  type Internet,
  joinCodesOf,
  type Kind,
  kinds,
  LEASE_TIMES,
  newVnet,
  PREFIXES,
  type VnetForm,
  withAddress,
} from './vnet';

/** What it's for: every kind, those that need an id of another family (guests or not) only while one is free. */
function kindChoices(id: ExtraId, d: Pick<VlanData, 'freeIds' | 'freeGuestIds'>): ChoiceOption<Kind>[] {
  return (Object.keys(kinds) as Kind[]).map((k) => {
    const guests = k === 'visitors';
    const other = guests !== isGuestNetwork(id);
    const full = other && (guests ? d.freeGuestIds.length === 0 : d.freeIds.length === 0);
    return {
      value: k,
      label: kinds[k].title,
      hint: full
        ? guests
          ? tx('vlans', 'subnetSheet.threeGuestNetworksIsTheMost')
          : tx('vlans', 'subnetSheet.eightOtherSubnetsIsTheMost')
        : kinds[k].text,
      icon: kindIcons[k],
      disabled: full,
    };
  });
}

/** Whether saving sets a speed limit: an SQM queue written enabled. */
function setsLimit(changes: readonly Change[]): boolean {
  return changes.some((c) => c.config === 'sqm' && c.op !== 'delete' && 'values' in c && c.values['enabled'] === '1');
}

const INTERNET = [
  {
    value: 'full',
    get label(): string {
      return tx('vlans', 'subnetSheet.yes');
    },
  },
  {
    value: 'no-upstream',
    get label(): string {
      return tx('vlans', 'subnetSheet.notTheModemsNetwork');
    },
    get title(): string {
      return tx('vlans', 'subnetSheet.theInternetButNotTheAddressesOf');
    },
  },
  {
    value: 'none',
    get label(): string {
      return tx('vlans', 'subnetSheet.no');
    },
  },
] as const satisfies readonly { value: Internet; label: string; title?: string }[];

export function SubnetSheet({
  data,
  id,
  added,
  links,
  onClose,
  onSubmit,
  onRemove,
  onKind,
  wed,
}: {
  data: VlanData;
  id: ExtraId;
  /** what it's for, for one being added: its form starts from that */
  added: Kind | undefined;
  links: Readonly<Record<string, PortLink>> | undefined;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  onRemove: () => void;
  /** a new one switched to a kind of the other family (guests or not): it starts again under such an id */
  onKind: (kind: Kind) => void;
  /** hardware offloading (WED): on, and what turns it off with a save that sets a speed limit */
  wed: { on: boolean; offChanges: () => Change[] };
}): ReactElement {
  const start = (saved: VlanForm, kind: Kind): VlanForm => {
    const others = saved.nets.filter((n) => n.id !== id);
    const vlans = saved.vlans.filter((v) => !(v.owner.kind === 'extra' && v.owner.id === id));
    const vid = freeVid(vlans, kinds[kind].vid);
    const f = newVnet(id, kind, freeAddress(Number(vid), rangesBesides(data, others, id)), data.ctx, {
      labels: others.map((n) => n.label),
      ssids: [...data.main.ssids, ...others.flatMap(wifiNames)],
    });
    // its ports kept when it's switched to another kind
    const v = vlanOf(saved.vlans, id);
    return {
      nets: [...others, f],
      vlans: [
        ...vlans,
        v === undefined
          ? { key: netKey(id), vid, owner: { kind: 'extra', id }, local: true, label: '', members: {} }
          : { ...v, vid },
      ],
    };
  };
  // a speed limit can't run beside WED: the save that sets one turns WED off first
  const submit = (changes: Change[]): Promise<string | undefined> =>
    onSubmit(wed.on && setsLimit(changes) ? [...wed.offChanges(), ...changes] : changes);
  const sheet = useVlanSheet(data, (saved) => (added === undefined ? saved : start(saved, added)), submit, { links });
  const { values, errors } = sheet;
  const i = values.nets.findIndex((n) => n.id === id);
  const f = values.nets[i];
  const j = values.vlans.findIndex((v) => v.owner.kind === 'extra' && v.owner.id === id);
  // none for one LuCI put on another device (br-lan.3): its ports are LuCI's
  const v = values.vlans[j];
  if (f === undefined) return <></>;
  // as on the router: none of it for one being added
  const saved = data.nets.find((n) => n.id === id);
  const fixedDevice = saved?.deviceFixed === true ? str(saved.iface, 'device') : undefined;
  // its zone renamed in LuCI: what it can reach is LuCI's, under that name
  const fixedZone = saved?.zoneFixed === true ? str(saved.zone, 'name') : undefined;
  const err = (at: string): string | undefined => errors[`nets[${String(i)}].${at}`];
  const set = (patch: Partial<VnetForm>): void => {
    sheet.set({ ...values, nets: values.nets.map((n) => (n.id === id ? { ...n, ...patch } : n)) });
  };
  const name = (key: string): string => {
    const o = values.vlans.find((x) => x.key === key);
    return o === undefined ? key : vlanName(o, data, values.nets);
  };
  const aps = data.ctx.radios.map((r) => `${id}_${r.name}`);
  const pool = id;
  const others = data.ctx.zones.filter((z) => z !== id);
  const fixedZones = new Set(data.nets.filter((n) => n.zoneFixed).map((n) => n.id));
  const allOthers: ExtraId[] = [...new Set([...others, ...values.nets.map((n) => n.id).filter((n) => n !== id)])].filter(
    (z) => !fixedZones.has(z),
  );
  const hasPpsk = namesLeadingTo(data.present.wireless, id).length > 0;
  const label = f.label.trim() === '' ? tx('vlans', 'subnetSheet.thisSubnet') : f.label.trim();
  const isNew = !data.nets.some((n) => n.id === id);
  const order = data.l2.ports.map((p) => p.device);
  const ways =
    (f.wifi.enabled ? 1 : 0) +
    namesLeadingTo(data.present.wireless, id).length +
    (v === undefined
      ? fixedDevice === undefined
        ? 0
        : 1
      : pluggedPorts(values.vlans, v.key, order).length + taggedPorts(values.vlans, v.key, order).length);
  const onVlan =
    v === undefined
      ? fixedDevice === undefined
        ? ''
        : tx('vlans', 'subnetSheet.onDevice', { device: fixedDevice })
      : tx('vlans', 'subnetSheet.onVlan', { vid: v.vid });
  const range = networkText(f.ipaddr, Number(f.prefix)) ?? `${f.ipaddr}/${f.prefix}`;
  const guest = isGuestNetwork(id);
  const codes = saved === undefined ? [] : joinCodesOf(saved.form, data.ctx.radios);
  const several = data.ctx.radios.length > 1;

  return (
    <EditorDialog
      edited={sheet.changes.length > 0}
      title={isNew ? (guest ? tx('vlans', 'subnetSheet.addAGuestNetwork') : tx('vlans', 'subnetSheet.addASubnet')) : label}
      description={
        isNew
          ? tx('vlans', 'subnetSheet.aNetworkOfItsOwnItsOwn', { range, onVlan })
          : tx('vlans', 'subnetSheet.ownZone', { range, onVlan, id })
      }
      onClose={onClose}
      status={
        <SheetStatus sheet={sheet}>
          {!isNew && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onRemove}>
              <Trash2Icon /> {tx('vlans', 'removeDialog.remove2')}
            </Button>
          )}
        </SheetStatus>
      }
      actions={
        <SheetActions
          sheet={sheet}
          save={
            isNew
              ? guest
                ? tx('vlans', 'subnetSheet.addGuestNetwork')
                : tx('vlans', 'subnetSheet.addSubnet')
              : tx('common', 'save')
          }
          onClose={onClose}
        />
      }
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-7 px-6 py-5 lg:grid-cols-2">
        {isNew && (
          <section className="flex flex-col gap-2 lg:col-span-2" aria-label={tx('vlans', 'subnetSheet.whatItsFor')}>
            <h3 className="text-base font-semibold">{tx('vlans', 'subnetSheet.whatItsFor')}</h3>
            <ChoiceCards
              label={tx('vlans', 'subnetSheet.whatItsFor')}
              value={f.kind}
              options={kindChoices(id, data)}
              columns={3}
              onChange={(k) => {
                if ((k === 'visitors') !== guest) onKind(k);
                else sheet.set(start(values, k));
              }}
            />
            <p className="text-xs text-muted-foreground">{tx('vlans', 'subnetSheet.switchingStartsTheSettingsBelowAgainFor')}</p>
          </section>
        )}

        {guest && (
          <Note tone="info" icon={<InfoIcon />} title={tx('vlans', 'subnetSheet.aGuestNetwork')} className="lg:col-span-2">
            <p>
              {tx('vlans', 'subnetSheet.itsOn')}{' '}
              <Link {...pageLink('wifi-guest')} className="font-medium link">
                {tx('vlans', 'subnetSheet.guestWiFi')}
              </Link>{' '}
              {tx('vlans', 'subnetSheet.andHomesGuestWiFiCardWith')}
            </p>
          </Note>
        )}

        <div className={cn('lg:col-span-2', (isNew || guest) && 'border-t')}>
          <Field
            id={`${id}-label`}
            label={tx('vlans', 'subnetSheet.name')}
            error={err('label')}
            {...explain(tx('vlans', 'subnetSheet.whatThesePagesCallItEG'), [`milkflint.${id}.label`])}
          >
            <Input
              id={`${id}-label`}
              value={f.label}
              maxLength={32}
              aria-invalid={err('label') !== undefined}
              onChange={(e) => {
                set({ label: e.target.value });
              }}
            />
          </Field>
        </div>

        <section className="flex flex-col gap-3 lg:col-span-2" aria-labelledby={`${id}-join`}>
          <div>
            <h3 id={`${id}-join`} className="text-base font-semibold">
              {tx('vlans', 'mainSheet.howDevicesJoin')}
            </h3>
            <p className="text-xs text-muted-foreground">{tx('vlans', 'subnetSheet.aDeviceIsOnThisSubnetWhen')}</p>
          </div>

          {fixedDevice !== undefined && (
            <Note tone="info" icon={<InfoIcon />} title={tx('vlans', 'subnetSheet.itsDeviceIsSetInLuCI', { fixedDevice })}>
              <p>
                <T ns="vlans" k="subnetSheet.itsPortsAndVLANAreSetThere" values={{ id }} />
              </p>
            </Note>
          )}

          {data.l2.bridge !== undefined && v !== undefined && (
            <div className="flex flex-col gap-2 border-t pt-3.5">
              <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                <span className="text-sm font-medium" id={`${id}-ports`}>
                  {tx('vlans', 'luciSheet.ports')}
                </span>
                <span className="text-xs text-muted-foreground">
                  {tx('vlans', 'subnetSheet.devicesPluggedIntoAChosenPortJoin')}
                </span>
              </div>
              <PortPicker
                label={tx('vlans', 'subnetSheet.portsFor', { label })}
                ports={data.l2.ports}
                vlans={values.vlans}
                vkey={v.key}
                name={name}
                links={links}
                elsewhere={data.elsewhere}
                onChange={(vlans) => {
                  sheet.set({ ...values, vlans });
                }}
              />
              <p className="text-xs text-muted-foreground">{tx('vlans', 'subnetSheet.aPortTakenOffGoesBackTo')}</p>
            </div>
          )}

          {data.l2.bridge !== undefined && v !== undefined && (
            <TrunkFields
              at={id}
              ports={data.l2.ports}
              vlans={values.vlans}
              vkey={v.key}
              vidError={errors[`vlans[${String(j)}].vid`]}
              section={`vlan${v.vid}`}
              elsewhere={data.elsewhere}
              onChange={(vlans) => {
                sheet.set({ ...values, vlans });
              }}
            />
          )}

          {ways === 0 && (
            <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('vlans', 'subnetSheet.nothingLeadsToItYet')}>
              <p>{tx('vlans', 'subnetSheet.turnItsWiFiOnOrChoose')}</p>
            </Note>
          )}
        </section>

        <section className="flex flex-col" aria-labelledby={`${id}-wifi-title`}>
          <h3 id={`${id}-wifi-title`} className="pb-1 text-base font-semibold">
            {tx('menu', 'group.wifi')}
          </h3>
          <div className="divide-y border-t">
            <Field
              id={`${id}-wifi`}
              trailing
              label={tx('vlans', 'subnetSheet.itsOwnWiFi')}
              {...explain(tx('vlans', 'subnetSheet.aWiFiNameOfItsOwn'), [...aps.map((a) => `wireless.${a}.disabled`)])}
            >
              <Switch
                id={`${id}-wifi`}
                checked={f.wifi.enabled}
                onCheckedChange={(on) => {
                  set({ wifi: { ...f.wifi, enabled: on } });
                }}
              />
            </Field>
            {err('wifi.enabled') !== undefined && (
              <Note tone="destructive" icon={<TriangleAlertIcon />}>
                {err('wifi.enabled')} {tx('vlans', 'subnetSheet.itsOn')}{' '}
                <Link {...pageLink('wifi')} className="font-medium link">
                  {tx('vlans', 'subnetSheet.networksRadios')}
                </Link>
                {tx('vlans', 'subnetSheet.orTurnThisOffToAddThe')}
              </Note>
            )}
            {f.wifi.enabled && (
              <>
                {f.wifi.same ? (
                  <CredsFields
                    at={`${id}-wifi`}
                    creds={f.wifi.creds}
                    saved={saved?.form.wifi.creds ?? f.wifi.creds}
                    ssidError={err('wifi.creds.ssid')}
                    keyError={err('wifi.creds.key')}
                    aps={aps}
                    onChange={(creds) => {
                      set({ wifi: { ...f.wifi, creds } });
                    }}
                  />
                ) : (
                  data.ctx.radios
                    .filter((r) => f.wifi.bands[r.name] === true)
                    .map((r) => (
                      <section key={r.name} aria-label={bandLabel(r.band)}>
                        <h4 className="pt-3.5 text-sm font-medium">{bandLabel(r.band)}</h4>
                        <div className="divide-y">
                          <CredsFields
                            at={`${id}-${r.name}`}
                            creds={f.wifi.own[r.name] ?? f.wifi.creds}
                            saved={saved?.form.wifi.own[r.name] ?? f.wifi.creds}
                            ssidError={err(`wifi.own.${r.name}.ssid`)}
                            keyError={err(`wifi.own.${r.name}.key`)}
                            aps={[`${id}_${r.name}`]}
                            onChange={(c) => {
                              set({ wifi: { ...f.wifi, own: { ...f.wifi.own, [r.name]: c } } });
                            }}
                          />
                        </div>
                      </section>
                    ))
                )}
                <BandsField
                  id={`${id}-bands`}
                  radios={data.ctx.radios}
                  bands={f.wifi.bands}
                  error={err('wifi.bands')}
                  why={tx('vlans', 'subnetSheet.whyWhichBandsIt')}
                  aps={aps}
                  onChange={(bands) => {
                    set({ wifi: { ...f.wifi, bands } });
                  }}
                />
                {several && (
                  <Field
                    id={`${id}-same`}
                    trailing
                    label={
                      data.ctx.radios.length === 2
                        ? tx('vlans', 'subnetSheet.sameNameOnBothBands')
                        : tx('vlans', 'subnetSheet.sameNameOnEveryBand')
                    }
                    {...explain(tx('vlans', 'subnetSheet.oneWiFiNameSecurityAndPassword'), [])}
                  >
                    <Switch
                      id={`${id}-same`}
                      checked={f.wifi.same}
                      onCheckedChange={(same) => {
                        if (same) {
                          // the first band that's on is what every band broadcasts from now on
                          const first = data.ctx.radios.find((r) => f.wifi.bands[r.name] === true);
                          set({
                            wifi: {
                              ...f.wifi,
                              same,
                              creds: (first === undefined ? undefined : f.wifi.own[first.name]) ?? f.wifi.creds,
                            },
                          });
                        } else {
                          set({
                            wifi: {
                              ...f.wifi,
                              same,
                              own: Object.fromEntries(data.ctx.radios.map((r) => [r.name, { ...f.wifi.creds }])),
                            },
                          });
                        }
                      }}
                    />
                  </Field>
                )}
                {codes.length > 0 && (
                  <Field
                    id={`${id}-qr`}
                    label={tx('vlans', 'subnetSheet.joinWithACamera')}
                    {...explain(tx('vlans', 'subnetSheet.aPhonePointedAtTheCodeJoins'), [])}
                  >
                    <div className="flex">
                      <JoinButton label={label} codes={codes} />
                    </div>
                  </Field>
                )}
                <Field
                  id={`${id}-hidden`}
                  trailing
                  label={tx('vlans', 'subnetSheet.hideTheWiFiName')}
                  {...explain(tx('vlans', 'subnetSheet.leftOutOfTheWiFiNetworks'), [...aps.map((a) => `wireless.${a}.hidden`)])}
                >
                  <Switch
                    id={`${id}-hidden`}
                    checked={f.wifi.hidden}
                    onCheckedChange={(hidden) => {
                      set({ wifi: { ...f.wifi, hidden } });
                    }}
                  />
                </Field>
                <StandardField
                  id={`${id}-standard`}
                  value={f.wifi.standard}
                  bands={data.ctx.radios.filter((r) => f.wifi.bands[r.name] === true).map((r) => r.band)}
                  error={err('wifi.standard')}
                  aps={aps}
                  onChange={(standard) => {
                    set({ wifi: { ...f.wifi, standard } });
                  }}
                />
              </>
            )}
            {(f.wifi.enabled || hasPpsk) && (
              <Field
                id={`${id}-isolate`}
                trailing
                label={tx('vlans', 'subnetSheet.keepWiFiDevicesApart')}
                {...explain(tx('vlans', 'subnetSheet.itsWiFiDevicesCantReachEach'), [...aps.map((a) => `wireless.${a}.isolate`)])}
              >
                <Switch
                  id={`${id}-isolate`}
                  checked={f.wifi.isolate}
                  onCheckedChange={(isolate) => {
                    set({ wifi: { ...f.wifi, isolate } });
                  }}
                />
              </Field>
            )}
            {!guest && <SubnetPasswords net={id} isNew={isNew} />}
          </div>
        </section>

        <div className="flex min-w-0 flex-col gap-7">
          <section className="flex flex-col" aria-labelledby={`${id}-access`}>
            <h3 id={`${id}-access`} className="pb-1 text-base font-semibold">
              {tx('vlans', 'subnetSheet.whatItCanReach')}
            </h3>
            {data.ctx.forwardAll && (
              <Note
                tone="warning"
                icon={<TriangleAlertIcon />}
                title={tx('vlans', 'subnetSheet.yourFirewallLetsEveryNetworkReachEvery')}
                className="mb-3"
              >
                <p>
                  {tx('vlans', 'subnetSheet.itsDefaultsForwardEverything')}
                  <Link {...pageLink('firewall')} className="font-medium link">
                    {tx('vlans', 'subnetSheet.firewall')}
                  </Link>
                  {tx('vlans', 'subnetSheet.zonesForwardIsAcceptSoTheseLimits')}
                </p>
              </Note>
            )}
            {fixedZone !== undefined ? (
              <Note
                tone="info"
                icon={<InfoIcon />}
                title={tx('vlans', 'subnetSheet.itsFirewallZoneIsNamedInLuCI', { fixedZone })}
              >
                <p>{tx('vlans', 'subnetSheet.whatItCanReachIsSetThere')}</p>
              </Note>
            ) : (
              <div className="divide-y border-t">
                <Field
                  id={`${id}-internet`}
                  label={tx('vlans', 'subnetSheet.internet')}
                  {...explain(tx('vlans', 'subnetSheet.notTheModemsNetworkTheInternetBut'), [
                    `firewall.${id}_wan`,
                    `firewall.${id}_upstream`,
                  ])}
                >
                  <Segmented
                    id={`${id}-internet`}
                    label={tx('vlans', 'subnetSheet.internet')}
                    value={f.internet}
                    options={INTERNET}
                    onChange={(internet) => {
                      set({ internet });
                    }}
                  />
                </Field>
                <Field
                  id={`${id}-from-lan`}
                  trailing
                  label={tx('vlans', 'subnetSheet.yourDevicesCanReachIt')}
                  status={f.fromLan && !f.mdns ? tx('vlans', 'subnetSheet.castingAndAirPlayWontFindItsDevices') : undefined}
                  {...explain(tx('vlans', 'subnetSheet.yourMainNetworksDevicesCanOpenIts'), [`firewall.lan_${id}`])}
                >
                  <Switch
                    id={`${id}-from-lan`}
                    checked={f.fromLan}
                    onCheckedChange={(fromLan) => {
                      set({ fromLan });
                    }}
                  />
                </Field>
                <Field
                  id={`${id}-to-lan`}
                  trailing
                  label={tx('vlans', 'subnetSheet.itCanReachYourDevices')}
                  {...explain(tx('vlans', 'subnetSheet.itsDevicesCanStartConnectionsToYour'), [`firewall.${id}_lan`])}
                >
                  <Switch
                    id={`${id}-to-lan`}
                    checked={f.toLan}
                    onCheckedChange={(toLan) => {
                      set({ toLan });
                    }}
                  />
                </Field>
                {f.toLan && (
                  <div className="py-3.5">
                    <Note
                      tone="warning"
                      icon={<TriangleAlertIcon />}
                      title={
                        f.fromLan
                          ? tx('vlans', 'subnetSheet.itsAsOpenToYourDevicesAs')
                          : tx('vlans', 'subnetSheet.itNoLongerProtectsYourDevices')
                      }
                    >
                      <p>
                        {f.fromLan
                          ? tx('vlans', 'subnetSheet.withBothWaysOnWhatsLeftOf')
                          : tx('vlans', 'subnetSheet.itsDevicesCanStartConnectionsToYour2')}
                      </p>
                    </Note>
                  </div>
                )}
                {allOthers.length > 0 && (
                  <Field
                    id={`${id}-others`}
                    label={tx('vlans', 'subnetSheet.otherSubnetsItCanReach')}
                    {...explain(
                      tx('vlans', 'subnetSheet.itsDevicesCanOpenConnectionsToThese'),
                      allOthers.map((o) => `firewall.${id}_to_${o}`),
                    )}
                  >
                    <div
                      className="flex flex-wrap gap-2"
                      role="group"
                      aria-label={tx('vlans', 'subnetSheet.otherSubnetsItCanReach')}
                    >
                      {allOthers.map((o) => {
                        const on = f.others.includes(o);
                        const title = values.nets.find((n) => n.id === o)?.label.trim() ?? data.labels[o];
                        return (
                          <button
                            key={o}
                            type="button"
                            aria-pressed={on}
                            onClick={() => {
                              set({ others: on ? f.others.filter((x) => x !== o) : [...f.others, o] });
                            }}
                            className={cn(
                              'h-9 cursor-pointer rounded-lg border px-3 text-sm transition-colors duration-fast',
                              on
                                ? 'border-primary bg-primary-subtle font-medium text-primary-subtle-foreground'
                                : 'bg-card text-muted-foreground hover:bg-accent hover:text-foreground',
                            )}
                          >
                            {title === '' ? data.labels[o] : title}
                          </button>
                        );
                      })}
                    </div>
                  </Field>
                )}
                <Field
                  id={`${id}-router`}
                  trailing
                  label={tx('vlans', 'subnetSheet.theRoutersPagesAndSSH')}
                  {...explain(tx('vlans', 'subnetSheet.itsDevicesCanOpenThesePagesAnd'), [
                    `firewall.${id}.input`,
                    `firewall.${id}_dns`,
                    `firewall.${id}_dhcp`,
                  ])}
                >
                  <Switch
                    id={`${id}-router`}
                    checked={f.router}
                    onCheckedChange={(router) => {
                      set({ router });
                    }}
                  />
                </Field>
              </div>
            )}
            <div className="divide-y border-t">
              <DiscoveryFields
                f={f}
                label={label}
                // what a zone renamed in LuCI lets through isn't known here
                blocked={!f.fromLan && !data.ctx.forwardAll && fixedZone === undefined}
                paused={!data.discovery.on && saved?.form.mdns === true}
                error={err('mdnsCustom')}
                onChange={set}
              />
            </div>
          </section>

          {data.ctx.sqm && fixedDevice === undefined && (
            <section className="flex flex-col" aria-labelledby={`${id}-speed`}>
              <h3 id={`${id}-speed`} className="pb-1 text-base font-semibold">
                {tx('vlans', 'subnetSheet.speed')}
              </h3>
              <div className="divide-y border-t">
                <SpeedFields
                  at={id}
                  down={f.downMbit}
                  up={f.upMbit}
                  error={err('downMbit') ?? err('upMbit')}
                  queue={saved?.shaper?.['.name'] ?? id}
                  wedOn={wed.on}
                  onChange={(speed) => {
                    set(speed);
                  }}
                />
              </div>
            </section>
          )}

          <MoreSettings
            title={tx('vlans', 'subnetSheet.addressesAndDHCP')}
            summary={addressSummary(f)}
            forceOpen={['ipaddr', 'dhcpFrom', 'dhcpTo', 'dns'].some((k) => err(k) !== undefined)}
          >
            <Field
              id={`${id}-ip`}
              label={tx('vlans', 'luciSheet.routerAddress')}
              error={err('ipaddr')}
              {...explain(tx('vlans', 'subnetSheet.theRoutersAddressOnThisSubnetIts'), [`network.${id}.ipaddr`])}
            >
              <Input
                id={`${id}-ip`}
                className="font-mono"
                disabled={saved?.addressFixed === true}
                value={f.ipaddr}
                aria-invalid={err('ipaddr') !== undefined}
                onChange={(e) => {
                  set(withAddress(f, { ipaddr: e.target.value.trim() }));
                }}
              />
            </Field>
            <Field
              id={`${id}-prefix`}
              label={tx('vlans', 'mainSheet.size')}
              {...explain(tx('vlans', 'subnetSheet.howManyDevicesItHasRoomFor'), [`network.${id}.ipaddr`])}
            >
              <Select
                disabled={saved?.addressFixed === true}
                value={f.prefix}
                onValueChange={(prefix) => {
                  set(withAddress(f, { prefix }));
                }}
              >
                <SelectTrigger id={`${id}-prefix`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {PREFIXES.map((p) => (
                    <SelectItem key={p.value} value={p.value}>
                      {p.label}
                    </SelectItem>
                  ))}
                  {!PREFIXES.some((p) => p.value === f.prefix) && (
                    <SelectItem value={f.prefix}>
                      <T ns="vlans" k="subnetSheet.setElsewhere" values={{ prefix: f.prefix }} />
                    </SelectItem>
                  )}
                </SelectContent>
              </Select>
            </Field>
            <Field
              id={`${id}-dhcp`}
              trailing
              label={tx('vlans', 'mainSheet.handOutAddresses')}
              {...explain(tx('vlans', 'subnetSheet.theRouterGivesItsDevicesTheirAddresses'), [`dhcp.${pool}.ignore`])}
            >
              <Switch
                id={`${id}-dhcp`}
                checked={f.dhcp}
                onCheckedChange={(dhcp) => {
                  set({ dhcp });
                }}
              />
            </Field>
            {f.dhcp && (
              <>
                <Field
                  id={`${id}-from`}
                  label={tx('vlans', 'subnetSheet.addressesFrom')}
                  error={err('dhcpFrom') ?? err('dhcpTo')}
                  {...explain(tx('vlans', 'subnetSheet.theFirstAndLastAddressItHands'), [
                    `dhcp.${pool}.start`,
                    `dhcp.${pool}.limit`,
                  ])}
                >
                  <div className="flex items-center gap-2">
                    <Input
                      id={`${id}-from`}
                      className="font-mono"
                      value={f.dhcpFrom}
                      aria-label={tx('vlans', 'mainSheet.firstAddress')}
                      aria-invalid={err('dhcpFrom') !== undefined}
                      onChange={(e) => {
                        set({ dhcpFrom: e.target.value.trim() });
                      }}
                    />
                    <span className="text-sm text-muted-foreground">{tx('vlans', 'subnetSheet.to')}</span>
                    <Input
                      id={`${id}-to`}
                      className="font-mono"
                      value={f.dhcpTo}
                      aria-label={tx('vlans', 'subnetSheet.lastAddress')}
                      aria-invalid={err('dhcpTo') !== undefined}
                      onChange={(e) => {
                        set({ dhcpTo: e.target.value.trim() });
                      }}
                    />
                  </div>
                </Field>
                <Field
                  id={`${id}-lease`}
                  label={tx('vlans', 'mainSheet.addressLease')}
                  {...explain(tx('vlans', 'subnetSheet.howLongADeviceKeepsItsAddress'), [`dhcp.${pool}.leasetime`])}
                >
                  <Select
                    value={f.leasetime}
                    onValueChange={(leasetime) => {
                      set({ leasetime });
                    }}
                  >
                    <SelectTrigger id={`${id}-lease`}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {LEASE_TIMES.map((l) => (
                        <SelectItem key={l.value} value={l.value}>
                          {l.label}
                        </SelectItem>
                      ))}
                      {!LEASE_TIMES.some((l) => l.value === f.leasetime) && (
                        <SelectItem value={f.leasetime}>
                          <T ns="vlans" k="subnetSheet.setElsewhere2" values={{ leasetime: f.leasetime }} />
                        </SelectItem>
                      )}
                    </SelectContent>
                  </Select>
                </Field>
                <Field
                  id={`${id}-dns`}
                  label={tx('vlans', 'subnetSheet.dNSServers')}
                  error={err('dns')}
                  {...explain(tx('vlans', 'subnetSheet.emptyTheRouterWithYourDNSPages'), [`dhcp.${pool}.dhcp_option`])}
                >
                  <Input
                    id={`${id}-dns`}
                    className="font-mono"
                    placeholder={tx('vlans', 'subnetSheet.theRouter')}
                    value={f.dns}
                    aria-invalid={err('dns') !== undefined}
                    onChange={(e) => {
                      set({ dns: e.target.value });
                    }}
                  />
                </Field>
              </>
            )}
            <Field
              id={`${id}-ipv6`}
              trailing
              label="IPv6"
              {...explain(tx('vlans', 'subnetSheet.itsDevicesGetIPv6AddressesFromYour'), [
                `network.${id}.ip6assign`,
                `dhcp.${pool}.ra`,
              ])}
            >
              <Switch
                id={`${id}-ipv6`}
                checked={f.ipv6}
                onCheckedChange={(ipv6) => {
                  set({ ipv6 });
                }}
              />
            </Field>
          </MoreSettings>
        </div>

        <div className="empty:hidden lg:col-span-2">
          <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
        </div>
      </div>
    </EditorDialog>
  );
}

/** The newest Wi-Fi standard the subnet's Wi-Fi shows, for older devices that won't join beside Wi-Fi 6. */
function StandardField({
  id,
  value,
  bands,
  error,
  aps,
  onChange,
}: {
  id: string;
  value: NetStandard;
  /** the bands it's on */
  bands: readonly string[];
  error: string | undefined;
  aps: readonly string[];
  onChange: (s: NetStandard) => void;
}): ReactElement {
  const has2g = bands.includes('2g');
  // Wi-Fi 5 is 5 GHz's: on 2.4 GHz alone it's Wi-Fi 4
  const offered = NET_STANDARDS.filter((s) => s !== 'ac' || bands.some((b) => b !== '2g') || value === 'ac');
  const label = (s: NetStandard): string =>
    s === 'ax'
      ? tx('vlans', 'subnetSheet.sameAsTheBandUpToWi')
      : s === 'ac' && has2g
        ? tx('vlans', 'subnetSheet.wiFi5WiFi4On')
        : standardLabel(s);
  return (
    <Field
      id={id}
      label={tx('vlans', 'subnetSheet.wiFiStandard')}
      error={error}
      {...explain(
        tx('vlans', 'subnetSheet.theNewestWiFiItShowsSome'),
        aps.map((a) => `wireless.${a}.hostapd_bss_options`),
      )}
    >
      <Select
        value={value}
        onValueChange={(v) => {
          onChange(v as NetStandard);
        }}
      >
        <SelectTrigger id={id} aria-invalid={error !== undefined}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {offered.map((s) => (
            <SelectItem key={s} value={s}>
              {label(s)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </Field>
  );
}
