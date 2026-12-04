// A VLAN's sheet on the VLANs tab: its ID and how each port carries it
// (untagged, tagged, not at all), and a pass-through VLAN's name. Who it's
// for is set up elsewhere: the main network and the subnets on the Subnets
// tab, a guest network on Guest Wi-Fi, a network made in LuCI there; a VLAN
// that only passes frames between ports has nothing more.
import { Link } from '@tanstack/react-router';
import { InfoIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import type { Change } from '@/lib/api/uci';
import { pageLink } from '@/lib/router';
import { isGuestNetwork } from '../wifi-guest/guest';
import type { PortLink } from './api';
import type { VlanEntry } from './bridge';
import { type VlanData, type VlanForm, vlanName, withoutPorts, withoutVlan } from './model';
import { PortRoles } from './port-roles';
import { SaveNote, SheetActions, SheetStatus } from './sheet-parts';
import { useVlanSheet } from './use-vlan-sheet';

/** What the sheet says a VLAN is, and where the rest of it is set. */
function about(v: VlanEntry, d: VlanData, leave: () => void): { description: string; elsewhere: ReactElement | undefined } {
  switch (v.owner.kind) {
    case 'lan':
      return {
        description: 'Your main network. Keep it VLAN 1 unless a managed switch or access point expects another number for it.',
        elsewhere: (
          <>
            Its address, DHCP and Wi-Fi are on the{' '}
            <Link {...pageLink('subnets')} className="font-medium link" onClick={leave}>
              Subnets
            </Link>{' '}
            tab.
          </>
        ),
      };
    case 'extra':
      return isGuestNetwork(v.owner.id)
        ? {
            description:
              'A guest network’s VLAN: give it ports to have devices plugged in there, or a tagged port for an access point’s guest network.',
            elsewhere: (
              <>
                Its Wi-Fi, address and what it can reach are on{' '}
                <Link {...pageLink('wifi-guest')} className="font-medium link" onClick={leave}>
                  Guest Wi-Fi
                </Link>
                .
              </>
            ),
          }
        : {
            description: `The VLAN of ${d.labels[v.owner.id]}, a subnet made here.`,
            elsewhere: (
              <>
                Its addresses, Wi-Fi and what it can reach are on the{' '}
                <Link {...pageLink('subnets')} className="font-medium link" onClick={leave}>
                  Subnets
                </Link>{' '}
                tab.
              </>
            ),
          };
    case 'iface':
      return {
        description: `LuCI’s network ${v.owner.name} is on this VLAN (${d.l2.bridge?.name ?? 'br-lan'}.${v.vid}).`,
        elsewhere: <>Its address and firewall are set in LuCI: Network → Interfaces → {v.owner.name}.</>,
      };
    case 'none':
      return {
        description:
          'Frames on it pass between its ports only, the router not on it: an IPTV feed from the modem’s port to the TV’s, a camera VLAN between two switches.',
        elsewhere: undefined,
      };
  }
}

export function VlanSheet({
  data,
  start,
  vkey,
  links,
  onClose,
  onSubmit,
}: {
  data: VlanData;
  /** the form as the sheet opens: with a guest network's new VLAN, or a new pass-through */
  start: (saved: VlanForm) => VlanForm;
  vkey: string;
  links: Readonly<Record<string, PortLink>> | undefined;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const sheet = useVlanSheet(data, start, onSubmit, { links });
  const { values, errors } = sheet;
  const j = values.vlans.findIndex((x) => x.key === vkey);
  const v = values.vlans[j];
  if (v === undefined) return <></>;
  const name = (key: string): string => {
    const o = values.vlans.find((x) => x.key === key);
    return o === undefined ? key : vlanName(o, data, values.nets);
  };
  const setVlan = (patch: Partial<VlanEntry>): void => {
    sheet.set({ ...values, vlans: values.vlans.map((x) => (x.key === vkey ? { ...x, ...patch } : x)) });
  };
  const { description, elsewhere } = about(v, data, onClose);
  const saved = sheet.saved.vlans.some((x) => x.key === vkey);
  const pass = v.owner.kind === 'none';
  // a guest network made before guest networks had a bridge section: nothing for its VLAN device to join
  const unbridged = v.owner.kind === 'extra' && data.l2.extraBridges[v.owner.id] === undefined;
  const extra = v.owner.kind === 'extra';
  const onPorts = Object.keys(sheet.saved.vlans.find((x) => x.key === vkey)?.members ?? {}).length > 0;
  const vidError = errors[`vlans[${String(j)}].vid`];
  // a pass-through deleted, or a guest network or subnet taken off its ports (its VLAN ID kept): one save
  const removal = pass ? (saved ? 'Delete this VLAN' : undefined) : extra && onPorts ? 'Take it off every port' : undefined;
  const savedVid = sheet.saved.vlans.find((x) => x.key === vkey)?.vid;
  const mainMoved = v.owner.kind === 'lan' && savedVid !== undefined && v.vid !== savedVid && vidError === undefined;
  // the bridge-vlan section: LuCI's own name, or the one the page gives it
  const sectionName = /^(?:main$|net:|new:)/.test(vkey) ? `vlan${v.vid}` : vkey;

  return (
    <EditorSheet
      title={pass && !saved ? 'Add a VLAN' : name(vkey)}
      description={description}
      onClose={onClose}
      status={
        <SheetStatus sheet={sheet}>
          {removal !== undefined && (
            <Button
              variant="ghost"
              className="-ml-2 text-destructive hover:text-destructive"
              disabled={sheet.submitting}
              onClick={() => {
                sheet.set(pass ? withoutVlan(values, vkey) : withoutPorts(values, vkey));
                sheet.save();
              }}
            >
              <Trash2Icon /> {removal}
            </Button>
          )}
        </SheetStatus>
      }
      actions={<SheetActions sheet={sheet} save={pass && !saved ? 'Add VLAN' : 'Save'} onClose={onClose} />}
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        <div className="divide-y border-t">
          {pass && (
            <Field
              id={`${vkey}-label`}
              label="Name"
              error={errors[`vlans[${String(j)}].label`]}
              {...explain('What this page calls it, e.g. IPTV.', [`milkflint.vlan${v.vid}.label`])}
            >
              <Input
                id={`${vkey}-label`}
                value={v.label}
                maxLength={32}
                placeholder={`VLAN ${v.vid}`}
                onChange={(e) => {
                  setVlan({ label: e.target.value });
                }}
              />
            </Field>
          )}
          <Field
            id={`${vkey}-vid`}
            label="VLAN ID"
            error={vidError}
            {...explain(
              'The number its frames carry on a tagged port: the switch or access point on that cable needs the same. 1 to 4094.',
              [`network.${sectionName}.vlan`],
            )}
          >
            <Input
              id={`${vkey}-vid`}
              inputMode="numeric"
              className="w-28 tabular"
              value={v.vid}
              aria-invalid={vidError !== undefined}
              onChange={(e) => {
                setVlan({ vid: e.target.value.trim() });
              }}
            />
          </Field>
          {pass && (
            <Field
              id={`${vkey}-local`}
              label="The router is on it too"
              {...explain(
                `Off: frames pass between its ports only. On: the router has a device for it (${data.l2.bridge?.name ?? 'br-lan'}.${v.vid}) for a network set up in LuCI.`,
                [`network.${sectionName}.local`],
              )}
            >
              <Switch
                id={`${vkey}-local`}
                checked={v.local}
                onCheckedChange={(local) => {
                  setVlan({ local });
                }}
              />
            </Field>
          )}
        </div>

        {unbridged ? (
          <Note tone="info" icon={<InfoIcon />} title="It needs saving once on Guest Wi-Fi first">
            <p>
              An earlier version of MilkFlint made it without a bridge of its own, which its ports join. Open it on{' '}
              <Link {...pageLink('wifi-guest')} className="font-medium link">
                Guest Wi-Fi
              </Link>{' '}
              and save it (nothing needs changing); then it can have ports here.
            </p>
          </Note>
        ) : (
          <section className="flex flex-col gap-2" aria-labelledby={`${vkey}-ports`}>
            <h3 id={`${vkey}-ports`} className="text-sm font-medium">
              Ports
            </h3>
            <PortRoles
              ports={data.l2.ports}
              vlans={values.vlans}
              vkey={vkey}
              name={name}
              links={links}
              elsewhere={data.elsewhere}
              onChange={(vlans) => {
                sheet.set({ ...values, vlans });
              }}
            />
            <p className="text-xs text-muted-foreground">
              Untagged: a device plugged in there is on this network. Tagged: for a managed switch or access point set up with
              VLAN {v.vid}.
            </p>
          </section>
        )}

        {mainMoved && (
          <Note tone="warning" icon={<TriangleAlertIcon />} title={`The main network moves to VLAN ${v.vid}`}>
            <p>
              Ports that carry it untagged keep it. A managed switch or access point that has it tagged needs VLAN {v.vid} too, or
              the devices behind it lose the router, and this page with them.
            </p>
          </Note>
        )}

        {elsewhere !== undefined && <p className="text-sm text-muted-foreground">{elsewhere}</p>}

        <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
      </div>
    </EditorSheet>
  );
}
