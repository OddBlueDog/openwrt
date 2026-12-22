// A subnet's sheet, for one made here: what it's for (while it's new), its
// name, then how devices join it (its own Wi-Fi, the ports they plug into,
// and a switch or access point on a tagged port), what it may reach, and
// its addresses folded away (they start right by themselves). Saving writes
// the network and its VLAN together, as OpenWrt lays a network out, so
// LuCI shows each part.
import { Link } from '@tanstack/react-router';
import { InfoIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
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
import { JoinButton } from '../wifi-guest/join-button';
import { bandLabel } from '../wifi-guest/model';
import { BandsField, CredsFields } from '../wifi-guest/creds-fields';
import { type NetStandard, NET_STANDARDS, standardLabel } from '../wifi/net-standard';
import type { PortLink } from './api';
import { netKey, vlanOf } from './bridge';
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
      hint: full ? (guests ? 'Three guest networks is the most.' : 'Eight other subnets is the most.') : kinds[k].text,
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
  { value: 'full', label: 'Yes' },
  {
    value: 'no-upstream',
    label: 'Not the modem’s network',
    title: 'The internet, but not the addresses of the network the router plugs into',
  },
  { value: 'none', label: 'No' },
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
  const allOthers: ExtraId[] = [...new Set([...others, ...values.nets.map((n) => n.id).filter((n) => n !== id)])];
  const label = f.label.trim() === '' ? 'This subnet' : f.label.trim();
  const isNew = !data.nets.some((n) => n.id === id);
  const order = data.l2.ports.map((p) => p.device);
  const ways =
    (f.wifi.enabled ? 1 : 0) +
    (v === undefined
      ? fixedDevice === undefined
        ? 0
        : 1
      : pluggedPorts(values.vlans, v.key, order).length + taggedPorts(values.vlans, v.key, order).length);
  const onVlan = v === undefined ? (fixedDevice === undefined ? '' : ` on ${fixedDevice}`) : ` on VLAN ${v.vid}`;
  const range = networkText(f.ipaddr, Number(f.prefix)) ?? `${f.ipaddr}/${f.prefix}`;
  const guest = isGuestNetwork(id);
  const codes = saved === undefined ? [] : joinCodesOf(saved.form, data.ctx.radios);
  const several = data.ctx.radios.length > 1;

  return (
    <EditorSheet
      title={isNew ? (guest ? 'Add a guest network' : 'Add a subnet') : label}
      description={
        isNew
          ? `A network of its own, ${range}${onVlan}: its own addresses, firewall zone and, if you like, Wi-Fi.`
          : `${range}${onVlan}. In LuCI it’s the interface ${id}, with its own zone and DHCP.`
      }
      onClose={onClose}
      status={
        <SheetStatus sheet={sheet}>
          {!isNew && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onRemove}>
              <Trash2Icon /> Remove
            </Button>
          )}
        </SheetStatus>
      }
      actions={
        <SheetActions sheet={sheet} save={isNew ? (guest ? 'Add guest network' : 'Add subnet') : 'Save'} onClose={onClose} />
      }
    >
      <div className="flex flex-col gap-7 px-6 py-5">
        {isNew && (
          <section className="flex flex-col gap-2" aria-label="What it’s for">
            <h3 className="text-base font-semibold">What it’s for</h3>
            <ChoiceCards
              label="What it’s for"
              value={f.kind}
              options={kindChoices(id, data)}
              columns={2}
              onChange={(k) => {
                if ((k === 'visitors') !== guest) onKind(k);
                else sheet.set(start(values, k));
              }}
            />
            <p className="text-xs text-muted-foreground">Switching starts the settings below again for that kind.</p>
          </section>
        )}

        {guest && (
          <Note tone="info" icon={<InfoIcon />} title="A guest network">
            <p>
              It’s on{' '}
              <Link {...pageLink('wifi-guest')} className="font-medium link">
                Guest Wi-Fi
              </Link>{' '}
              and Home’s Guest Wi-Fi card with its join code, and Device control can turn its internet off.
            </p>
          </Note>
        )}

        <div className="divide-y border-t">
          <Field
            id={`${id}-label`}
            label="Name"
            error={err('label')}
            {...explain('What these pages call it, e.g. Cameras. Devices see its Wi-Fi name, not this.', [
              `milkflint.${id}.label`,
            ])}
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

        <section className="flex flex-col gap-3" aria-labelledby={`${id}-join`}>
          <div>
            <h3 id={`${id}-join`} className="text-base font-semibold">
              How devices join
            </h3>
            <p className="text-xs text-muted-foreground">
              A device is on this subnet when it connects one of these ways, and gets an address from it by itself.
            </p>
          </div>

          <div className="divide-y border-t">
            <Field
              id={`${id}-wifi`}
              label="Its own Wi-Fi"
              {...explain('A Wi-Fi name of its own: phones and laptops that join it are on this subnet.', [
                ...aps.map((a) => `wireless.${a}.disabled`),
              ])}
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
                {err('wifi.enabled')} It’s on{' '}
                <Link {...pageLink('wifi')} className="font-medium link">
                  Networks &amp; radios
                </Link>
                . Or turn this off to add the network without Wi-Fi.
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
                  why="Which bands it’s on. Each Wi-Fi name adds its own beacons, about 0.5% of a band’s airtime. Many smart-home devices only use 2.4 GHz."
                  aps={aps}
                  onChange={(bands) => {
                    set({ wifi: { ...f.wifi, bands } });
                  }}
                />
                {several && (
                  <Field
                    id={`${id}-same`}
                    label={data.ctx.radios.length === 2 ? 'Same name on both bands' : 'Same name on every band'}
                    {...explain(
                      'One Wi-Fi name, security and password everywhere. Turn it off to give each band its own, e.g. a 2.4 GHz name for devices that can’t use 5 GHz.',
                      [],
                    )}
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
                    label="Join with a camera"
                    {...explain('A phone pointed at the code joins its Wi-Fi without typing the password: as saved.', [])}
                  >
                    <div className="flex">
                      <JoinButton label={label} codes={codes} />
                    </div>
                  </Field>
                )}
                <Field
                  id={`${id}-hidden`}
                  label="Hide the Wi-Fi name"
                  {...explain(
                    'Left out of the Wi-Fi networks devices list: one joins by typing the name, or with the QR code. It’s the password that keeps others out, not this.',
                    [...aps.map((a) => `wireless.${a}.hidden`)],
                  )}
                >
                  <Switch
                    id={`${id}-hidden`}
                    checked={f.wifi.hidden}
                    onCheckedChange={(hidden) => {
                      set({ wifi: { ...f.wifi, hidden } });
                    }}
                  />
                </Field>
                <Field
                  id={`${id}-isolate`}
                  label="Keep Wi-Fi devices apart"
                  {...explain(
                    'Its Wi-Fi devices can’t reach each other. Devices on its ports still can: a switch passes their traffic without the router.',
                    [...aps.map((a) => `wireless.${a}.isolate`)],
                  )}
                >
                  <Switch
                    id={`${id}-isolate`}
                    checked={f.wifi.isolate}
                    onCheckedChange={(isolate) => {
                      set({ wifi: { ...f.wifi, isolate } });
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
          </div>

          {fixedDevice !== undefined && (
            <Note tone="info" icon={<InfoIcon />} title={`Its device is set in LuCI: ${fixedDevice}`}>
              <p>
                Its ports and VLAN are set there (Network → Interfaces → {id}), so these pages leave them as they are. The rest of
                its settings are here.
              </p>
            </Note>
          )}

          {data.l2.bridge !== undefined && v !== undefined && (
            <div className="flex flex-col gap-2 border-t pt-3.5">
              <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                <span className="text-sm font-medium" id={`${id}-ports`}>
                  Ports
                </span>
                <span className="text-xs text-muted-foreground">Devices plugged into a chosen port join it.</span>
              </div>
              <PortPicker
                label={`Ports for ${label}`}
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
              <p className="text-xs text-muted-foreground">
                A port taken off goes back to the main network. A plain switch on a chosen port puts everything on it here too.
              </p>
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
            <Note tone="warning" icon={<TriangleAlertIcon />} title="Nothing leads to it yet">
              <p>Turn its Wi-Fi on or choose a port, or no device can join it.</p>
            </Note>
          )}
        </section>

        <section className="flex flex-col" aria-labelledby={`${id}-access`}>
          <h3 id={`${id}-access`} className="pb-1 text-base font-semibold">
            What it can reach
          </h3>
          {data.ctx.forwardAll && (
            <Note
              tone="warning"
              icon={<TriangleAlertIcon />}
              title="Your firewall lets every network reach every other"
              className="mb-3"
            >
              <p>
                Its defaults forward everything (
                <Link {...pageLink('firewall')} className="font-medium link">
                  Firewall
                </Link>
                , Zones: Forward is accept), so these limits don’t hold. Set Forward to reject there to have them.
              </p>
            </Note>
          )}
          {fixedZone !== undefined ? (
            <Note tone="info" icon={<InfoIcon />} title={`Its firewall zone is named in LuCI: ${fixedZone}`}>
              <p>
                What it can reach is set there (Network → Firewall), under that name, so these pages leave its zone, forwardings
                and rules as they are. The rest of its settings are here.
              </p>
            </Note>
          ) : (
            <div className="divide-y border-t">
              <Field
                id={`${id}-internet`}
                label="Internet"
                {...explain(
                  'Not the modem’s network: the internet, but not the private addresses (10.x, 172.16–31.x, 192.168.x) on the router’s internet side, such as your modem’s or an upstream router’s pages.',
                  [`firewall.${id}_wan`, `firewall.${id}_upstream`],
                )}
              >
                <Segmented
                  id={`${id}-internet`}
                  label="Internet"
                  value={f.internet}
                  options={INTERNET}
                  onChange={(internet) => {
                    set({ internet });
                  }}
                />
              </Field>
              <Field
                id={`${id}-from-lan`}
                label="Your devices can reach it"
                status={
                  f.fromLan
                    ? 'Casting and AirPlay won’t find its devices: keep speakers and TVs on your main network.'
                    : undefined
                }
                {...explain(
                  'Your main network’s devices can open its devices’ pages, and apps that connect to them by address, such as a camera’s. Its devices still can’t start connections back, so they can’t reach yours. Casting, AirPlay and apps that find devices by themselves use discovery (mDNS, SSDP), which stays inside a subnet: a phone on your main network won’t see a speaker or TV here.',
                  [`firewall.lan_${id}`],
                )}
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
                label="It can reach your devices"
                {...explain(
                  'Its devices can start connections to your main network’s devices. Off, replies to your devices’ own connections still come back; only new connections from here are stopped.',
                  [`firewall.${id}_lan`],
                )}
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
                    title={f.fromLan ? 'It’s as open to your devices as your main network' : 'It no longer protects your devices'}
                  >
                    <p>
                      {f.fromLan
                        ? 'With both ways on, what’s left of the subnet is its own addresses and what it may reach on the internet and the router. Turn “It can reach your devices” off to have its protection back.'
                        : 'Its devices can start connections to your computers and phones, so a hacked plug or camera could reach them. Turn it on only for something that needs it, such as a hub that controls devices on your main network.'}
                    </p>
                  </Note>
                </div>
              )}
              {allOthers.length > 0 && (
                <Field
                  id={`${id}-others`}
                  label="Other subnets it can reach"
                  {...explain(
                    'Its devices can open connections to these guest networks and subnets.',
                    allOthers.map((o) => `firewall.${id}_to_${o}`),
                  )}
                >
                  <div className="flex flex-wrap gap-2" role="group" aria-label="Other subnets it can reach">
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
                label="The router’s pages and SSH"
                {...explain(
                  'Its devices can open these pages and the router’s other services. Off, they get only what a network needs: DNS and DHCP.',
                  [`firewall.${id}.input`, `firewall.${id}_dns`, `firewall.${id}_dhcp`],
                )}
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
        </section>

        {data.ctx.sqm && fixedDevice === undefined && (
          <section className="flex flex-col" aria-labelledby={`${id}-speed`}>
            <h3 id={`${id}-speed`} className="pb-1 text-base font-semibold">
              Speed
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
          title="Addresses and DHCP"
          summary={addressSummary(f)}
          forceOpen={['ipaddr', 'dhcpFrom', 'dhcpTo', 'dns'].some((k) => err(k) !== undefined)}
        >
          <Field
            id={`${id}-ip`}
            label="Router address"
            error={err('ipaddr')}
            {...explain(
              'The router’s address on this subnet, its devices’ gateway; they get addresses beside it. Chosen to clash with no other network.',
              [`network.${id}.ipaddr`],
            )}
          >
            <Input
              id={`${id}-ip`}
              className="font-mono"
              value={f.ipaddr}
              aria-invalid={err('ipaddr') !== undefined}
              onChange={(e) => {
                set(withAddress(f, { ipaddr: e.target.value.trim() }));
              }}
            />
          </Field>
          <Field id={`${id}-prefix`} label="Size" {...explain('How many devices it has room for.', [`network.${id}.ipaddr`])}>
            <Select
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
                  <SelectItem value={f.prefix}>/{f.prefix} (set elsewhere)</SelectItem>
                )}
              </SelectContent>
            </Select>
          </Field>
          <Field
            id={`${id}-dhcp`}
            label="Hand out addresses"
            {...explain('The router gives its devices their addresses (DHCP). Off, each device needs one set by hand.', [
              `dhcp.${pool}.ignore`,
            ])}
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
                label="Addresses from"
                error={err('dhcpFrom') ?? err('dhcpTo')}
                {...explain('The first and last address it hands out.', [`dhcp.${pool}.start`, `dhcp.${pool}.limit`])}
              >
                <div className="flex items-center gap-2">
                  <Input
                    id={`${id}-from`}
                    className="font-mono"
                    value={f.dhcpFrom}
                    aria-label="First address"
                    aria-invalid={err('dhcpFrom') !== undefined}
                    onChange={(e) => {
                      set({ dhcpFrom: e.target.value.trim() });
                    }}
                  />
                  <span className="text-sm text-muted-foreground">to</span>
                  <Input
                    id={`${id}-to`}
                    className="font-mono"
                    value={f.dhcpTo}
                    aria-label="Last address"
                    aria-invalid={err('dhcpTo') !== undefined}
                    onChange={(e) => {
                      set({ dhcpTo: e.target.value.trim() });
                    }}
                  />
                </div>
              </Field>
              <Field
                id={`${id}-lease`}
                label="Address lease"
                {...explain('How long a device keeps its address before it asks again.', [`dhcp.${pool}.leasetime`])}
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
                      <SelectItem value={f.leasetime}>{f.leasetime} (set elsewhere)</SelectItem>
                    )}
                  </SelectContent>
                </Select>
              </Field>
              <Field
                id={`${id}-dns`}
                label="DNS servers"
                error={err('dns')}
                {...explain(
                  'Empty: the router, with your DNS page’s settings and blocklists. Up to two addresses send its devices elsewhere.',
                  [`dhcp.${pool}.dhcp_option`],
                )}
              >
                <Input
                  id={`${id}-dns`}
                  className="font-mono"
                  placeholder="The router"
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
            label="IPv6"
            {...explain('Its devices get IPv6 addresses from your internet connection’s range, as your main network’s do.', [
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

        <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
      </div>
    </EditorSheet>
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
    s === 'ax' ? 'Same as the band (up to Wi-Fi 6)' : s === 'ac' && has2g ? 'Wi-Fi 5 (Wi-Fi 4 on 2.4 GHz)' : standardLabel(s);
  return (
    <Field
      id={id}
      label="Wi-Fi standard"
      error={error}
      {...explain(
        'The newest Wi-Fi it shows. Some older devices (cameras, printers, smart plugs) won’t join a network that shows Wi-Fi 6: Wi-Fi 4 suits them. Devices that can do more still join it, at that standard’s speeds. The band’s other networks keep its own Wi-Fi mode.',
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
