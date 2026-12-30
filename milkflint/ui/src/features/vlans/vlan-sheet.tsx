import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// A VLAN's editor on the VLANs tab: its ID and how each port carries it
// (untagged, tagged, not at all), and a pass-through VLAN's name. Who it's
// for is set up elsewhere: the main network and the subnets on the Subnets
// tab, a guest network on Guest Wi-Fi, a network made in LuCI there; a VLAN
// that only passes frames between ports has nothing more.
import { Link } from '@tanstack/react-router';
import { InfoIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorDialog } from '@/components/editor-sheet';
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
        description: tx('vlans', 'vlanSheet.yourMainNetworkKeepItVLAN1'),
        elsewhere: (
          <>
            {tx('vlans', 'vlanSheet.itsAddressDHCPAndWiFiAre')}{' '}
            <Link {...pageLink('subnets')} className="font-medium link" onClick={leave}>
              {tx('vlans', 'subnetsTab.subnets')}
            </Link>
            {carryOn(tx('vlans', 'vlanSheet.tab'))}
          </>
        ),
      };
    case 'extra':
      return isGuestNetwork(v.owner.id)
        ? {
            description: tx('vlans', 'vlanSheet.aGuestNetworksVLANGiveItPorts'),
            elsewhere: (
              <>
                {tx('vlans', 'vlanSheet.itsWiFiAddressAndWhatIt')}{' '}
                <Link {...pageLink('wifi-guest')} className="font-medium link" onClick={leave}>
                  {tx('vlans', 'subnetSheet.guestWiFi')}
                </Link>
                .
              </>
            ),
          }
        : {
            description: tx('vlans', 'vlanSheet.theVLANOfASubnetMadeHere', { value: d.labels[v.owner.id] }),
            elsewhere: (
              <>
                {tx('vlans', 'vlanSheet.itsAddressesWiFiAndWhatIt')}{' '}
                <Link {...pageLink('subnets')} className="font-medium link" onClick={leave}>
                  {tx('vlans', 'subnetsTab.subnets')}
                </Link>
                {carryOn(tx('vlans', 'vlanSheet.tab'))}
              </>
            ),
          };
    case 'iface':
      return {
        description: tx('vlans', 'vlanSheet.luCIsNetworkIsOnThisVLAN', {
          name: v.owner.name,
          value: d.l2.bridge?.name ?? 'br-lan',
          vid: v.vid,
        }),
        elsewhere: (
          <>
            <T ns="vlans" k="vlanSheet.itsAddressAndFirewallAreSetIn" values={{ name: v.owner.name }} />
          </>
        ),
      };
    case 'none':
      return {
        description: tx('vlans', 'vlanSheet.framesOnItPassBetweenItsPorts'),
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
  const removal = pass
    ? saved
      ? tx('vlans', 'vlanSheet.deleteThisVLAN')
      : undefined
    : extra && onPorts
      ? tx('vlans', 'vlanSheet.takeItOffEveryPort')
      : undefined;
  const savedVid = sheet.saved.vlans.find((x) => x.key === vkey)?.vid;
  const mainMoved = v.owner.kind === 'lan' && savedVid !== undefined && v.vid !== savedVid && vidError === undefined;
  // the bridge-vlan section: LuCI's own name, or the one the page gives it
  const sectionName = /^(?:main$|net:|new:)/.test(vkey) ? `vlan${v.vid}` : vkey;

  return (
    <EditorDialog
      size="md"
      edited={sheet.changes.length > 0}
      title={pass && !saved ? tx('vlans', 'tableSheet.addAVLAN') : name(vkey)}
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
                const next = pass
                  ? withoutVlan(values, vkey)
                  : withoutPorts(
                      savedVid === undefined
                        ? values
                        : { ...values, vlans: values.vlans.map((x) => (x.key === vkey ? { ...x, vid: savedVid } : x)) },
                      vkey,
                    );
                sheet.set(next);
                sheet.save();
              }}
            >
              <Trash2Icon /> {removal}
            </Button>
          )}
        </SheetStatus>
      }
      actions={
        <SheetActions
          sheet={sheet}
          save={pass && !saved ? tx('vlans', 'vlanSheet.addVlan') : tx('common', 'save')}
          onClose={onClose}
        />
      }
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        <div className="divide-y border-t">
          {pass && (
            <Field
              id={`${vkey}-label`}
              label={tx('vlans', 'subnetSheet.name')}
              error={errors[`vlans[${String(j)}].label`]}
              {...explain(tx('vlans', 'vlanSheet.whatThisPageCallsItEG'), [`milkflint.vlan${v.vid}.label`])}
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
            label={tx('vlans', 'mainSheet.vLANID')}
            error={vidError}
            {...explain(tx('vlans', 'vlanSheet.theNumberItsFramesCarryOnA'), [`network.${sectionName}.vlan`])}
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
              label={tx('vlans', 'vlanSheet.theRouterIsOnItToo')}
              {...explain(
                tx('vlans', 'vlanSheet.offFramesPassBetweenItsPortsOnly', {
                  value: data.l2.bridge?.name ?? 'br-lan',
                  vid: v.vid,
                }),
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
          <Note tone="info" icon={<InfoIcon />} title={tx('vlans', 'vlanSheet.itNeedsSavingOnceOnGuestWi')}>
            <p>
              {tx('vlans', 'vlanSheet.anEarlierVersionOfMilkFlintMadeIt')}{' '}
              <Link {...pageLink('wifi-guest')} className="font-medium link">
                {tx('vlans', 'subnetSheet.guestWiFi')}
              </Link>{' '}
              {tx('vlans', 'vlanSheet.andSaveItNothingNeedsChangingThen')}
            </p>
          </Note>
        ) : (
          <section className="flex flex-col gap-2" aria-labelledby={`${vkey}-ports`}>
            <h3 id={`${vkey}-ports`} className="text-sm font-medium">
              {tx('vlans', 'luciSheet.ports')}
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
              <T ns="vlans" k="vlanSheet.untaggedADevicePluggedInThereIs" values={{ vid: v.vid }} />
            </p>
          </section>
        )}

        {mainMoved && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={tx('vlans', 'vlanSheet.theMainNetworkMovesToVLAN', { vid: v.vid })}
          >
            <p>
              <T ns="vlans" k="vlanSheet.portsThatCarryItUntaggedKeepIt" values={{ vid: v.vid }} />
            </p>
          </Note>
        )}

        {elsewhere !== undefined && <p className="text-sm text-muted-foreground">{elsewhere}</p>}

        <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
      </div>
    </EditorDialog>
  );
}
