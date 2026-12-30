import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The main network's editor: the router's
// address and the addresses it hands out (the same settings LAN & DHCP
// edits, saved the same way), its VLAN ID shown fixed (1, unless the VLANs
// tab changed it for a switch that expects another), its Wi-Fi names and
// the ports devices plug into. One save writes the address and the ports
// together. A new address moves the router, after asking, and this page goes
// with it; the editor stays open until the move went through.
import { evaluate } from '@tanstack/react-form';
import { LockIcon, TriangleAlertIcon, WifiIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { EditorDialog } from '@/components/editor-sheet';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { GoLink } from '@/components/page-kit';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { Change } from '@/lib/api/uci';
import { pageLink } from '@/lib/router';
import { routerUrl } from '@/lib/router-url';
import {
  hostCount,
  type LanForm,
  leaseLabel,
  leaseTimes,
  moreSummary,
  moves,
  netmaskOf,
  prefixes,
  range,
  toChanges,
} from '../lan/model';
import { lostTargets } from '../subnet-targets';
import type { PortLink } from './api';
import { mainVlan } from './bridge';
import { type VlanData, vlanName } from './model';
import { PortPicker } from './port-picker';
import { LockoutDialog, SaveNote, SheetStatus } from './sheet-parts';
import { useVlanSheet } from './use-vlan-sheet';
import { mainErrors } from './subnets';

export function MainSheet({
  data,
  lan: saved,
  links,
  onClose,
  onSubmit,
  onMove,
}: {
  data: VlanData;
  /** the LAN's address and DHCP, as LAN & DHCP has them */
  lan: LanForm;
  links: Readonly<Record<string, PortLink>> | undefined;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** a save that moves the router: this page carries on at the new address; the failure's message, if it didn't */
  onMove: (changes: Change[], url: string) => Promise<string | undefined>;
}): ReactElement {
  const [lan, setLan] = useState(saved);
  // the LAN's settings as the sheet last took them: new ones from the router replace an untouched form
  const [base, setBase] = useState(saved);
  if (!evaluate(base, saved)) {
    setBase(saved);
    if (evaluate(lan, base)) setLan(saved);
  }
  // the ports' form; this sheet saves it with the LAN's own changes, below
  const sheet = useVlanSheet(
    data,
    (s) => s,
    () => Promise.resolve(undefined),
    { links },
  );
  const [failed, setFailed] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const [lockoutAsk, setLockoutAsk] = useState(false);
  const { values } = sheet;
  const main = mainVlan(values.vlans);
  const errors = mainErrors(lan, saved, data, values.nets);
  const firstError = Object.values(errors)[0] ?? sheet.firstError;
  const lanChanged = !evaluate(lan, saved);
  const moving = moves(lan, saved);
  const set = (patch: Partial<LanForm>): void => {
    setLan({ ...lan, ...patch });
  };
  // the ports' lockouts, and what turning the DHCP server off leaves devices without
  const lockouts = sheet.lockouts;
  const warnings = [
    ...(saved.dhcp && !lan.dhcp ? [tx('vlans', 'mainSheet.devicesThatJoinYourMainNetworkGet')] : []),
    ...(lostTargets(saved.targets ?? [], saved, lan).length > 0 ? [tx('lan', 'move.targets')] : []),
    ...sheet.warnings,
  ];
  const save = async (): Promise<void> => {
    setAsking(false);
    setBusy(true);
    setFailed(undefined);
    const all = [...(lanChanged ? toChanges(lan, saved) : []), ...sheet.changes];
    const end = moving ? await onMove(all, routerUrl(lan.ipaddr)) : await onSubmit(all);
    setFailed(end);
    setBusy(false);
  };
  const name = (key: string): string => {
    const o = values.vlans.find((x) => x.key === key);
    return o === undefined ? key : vlanName(o, data, values.nets);
  };
  const r = range(lan);
  const prefixOptions = [
    ...prefixes.map((p) => ({
      value: p,
      label: tx('vlans', 'mainSheet.prefixSize', { prefix: p, mask: netmaskOf(Number(p)), size: hostCount(Number(p)) }),
    })),
    ...((prefixes as readonly string[]).includes(lan.prefix) ? [] : [{ value: lan.prefix, label: `/${lan.prefix}` }]),
  ];
  const leaseOptions = [
    ...leaseTimes.map((t) => ({ value: t.value, label: t.label })),
    ...(leaseTimes.some((t) => t.value === lan.leasetime) ? [] : [{ value: lan.leasetime, label: lan.leasetime }]),
  ];

  return (
    <EditorDialog
      edited={sheet.changes.length > 0 || lanChanged}
      title={tx('vlans', 'mainSheet.mainNetwork')}
      description={tx('vlans', 'mainSheet.yourOwnDevicesNetworkThisPageAnswers', { value: routerUrl(saved.ipaddr) })}
      onClose={onClose}
      status={<SheetStatus sheet={{ ...sheet, failed, firstError }} />}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button
            disabled={firstError !== undefined || busy || (sheet.changes.length === 0 && !lanChanged)}
            onClick={() => {
              if (moving) setAsking(true);
              else if (lockouts.length > 0) setLockoutAsk(true);
              else void save();
            }}
          >
            {moving ? tx('vlans', 'mainSheet.saveAndMove') : tx('common', 'save')}
          </Button>
        </>
      }
    >
      <div className="grid grid-cols-1 gap-x-10 gap-y-7 px-6 py-5 lg:grid-cols-2">
        <section className="flex flex-col gap-3 lg:col-span-2" aria-labelledby="main-join">
          <div>
            <h3 id="main-join" className="text-base font-semibold">
              {tx('vlans', 'mainSheet.howDevicesJoin')}
            </h3>
            <p className="text-xs text-muted-foreground">{tx('vlans', 'mainSheet.yourWiFiAndEveryPortNo')}</p>
          </div>
          {data.l2.bridge !== undefined && main !== undefined && (
            <div className="flex flex-col gap-2 border-t pt-3.5">
              <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                <span className="text-sm font-medium">{tx('vlans', 'luciSheet.ports')}</span>
                <span className="text-xs text-muted-foreground">{tx('vlans', 'mainSheet.devicesPluggedIntoAChosenPortAre')}</span>
              </div>
              <PortPicker
                label={tx('vlans', 'mainSheet.portsForTheMainNetwork')}
                ports={data.l2.ports}
                vlans={values.vlans}
                vkey={main.key}
                name={name}
                links={links}
                elsewhere={data.elsewhere}
                onChange={(vlans) => {
                  sheet.set({ ...values, vlans });
                }}
              />
              <p className="text-xs text-muted-foreground">{tx('vlans', 'mainSheet.aPortTakenOffIsLeftUnused')}</p>
            </div>
          )}
        </section>

        <section className="flex flex-col" aria-labelledby="main-addresses">
          <h3 id="main-addresses" className="pb-1 text-base font-semibold">
            {tx('vlans', 'luciSheet.addresses')}
          </h3>
          <div className="divide-y border-t">
            <Field
              id="main-ip"
              label={tx('vlans', 'luciSheet.routerAddress')}
              error={errors['ipaddr']}
              {...explain(tx('vlans', 'mainSheet.whereYouOpenThesePagesAndYour'), ['network.lan.ipaddr'])}
            >
              <Input
                id="main-ip"
                className="font-mono"
                disabled={lan.customRelay === true}
                value={lan.ipaddr}
                aria-invalid={errors['ipaddr'] !== undefined}
                onChange={(e) => {
                  set({ ipaddr: e.target.value.trim() });
                }}
              />
            </Field>
            <Field
              id="main-prefix"
              label={tx('vlans', 'mainSheet.size')}
              {...explain(tx('vlans', 'mainSheet.howManyAddressesItHasALarger'), [
                lan.cidrStyle ? 'network.lan.ipaddr (as address/prefix)' : 'network.lan.netmask',
              ])}
            >
              <Select
                disabled={lan.customRelay === true}
                value={lan.prefix}
                onValueChange={(prefix) => {
                  set({ prefix });
                }}
              >
                <SelectTrigger id="main-prefix">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {prefixOptions.map((p) => (
                    <SelectItem key={p.value} value={p.value}>
                      {p.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field
              id="main-dhcp"
              trailing
              label={tx('vlans', 'mainSheet.handOutAddresses')}
              status={
                lan.relay === true || lan.customRelay === true ? (
                  <GoLink to={pageLink('lan')}>{tx('vlans', 'mainSheet.dHCPRelaySettings')}</GoLink>
                ) : undefined
              }
              {...explain(tx('vlans', 'mainSheet.theRouterGivesYourDevicesTheirAddresses'), ['dhcp.lan.ignore'])}
            >
              <Switch
                id="main-dhcp"
                checked={lan.dhcp}
                disabled={lan.relay === true || lan.customRelay === true}
                onCheckedChange={(dhcp) => {
                  set({ dhcp });
                }}
              />
            </Field>
            <Field
              id="main-vid"
              trailing
              label={tx('vlans', 'mainSheet.vLANID')}
              status={tx('vlans', 'mainSheet.statusChangedOnlyOn')}
              {...explain(tx('vlans', 'mainSheet.fixedHereSoNothingOnThisPage'), ['network.lan.device'])}
            >
              <span className="inline-flex h-9 items-center gap-1.5 text-sm font-medium tabular">
                <LockIcon className="size-3.5 text-muted-foreground" aria-hidden="true" />
                {main?.vid ?? '1'}
              </span>
            </Field>
          </div>
          {lan.dhcp && lan.customRelay !== true && (
            <MoreSettings
              title={tx('vlans', 'mainSheet.addressesItHandsOut')}
              summary={moreSummary(lan)}
              forceOpen={errors['start'] !== undefined || errors['limit'] !== undefined}
            >
              <Field
                id="main-start"
                label={tx('vlans', 'mainSheet.firstAddress')}
                error={errors['start']}
                {...explain(tx('vlans', 'mainSheet.countedFromTheNetworksStart100Is'), ['dhcp.lan.start'])}
              >
                <Input
                  id="main-start"
                  inputMode="numeric"
                  className="w-28 tabular"
                  value={lan.start}
                  aria-invalid={errors['start'] !== undefined}
                  onChange={(e) => {
                    set({ start: e.target.value.trim() });
                  }}
                />
              </Field>
              <Field
                id="main-limit"
                label={tx('vlans', 'mainSheet.howMany')}
                error={errors['limit']}
                {...explain(
                  r !== undefined && errors['start'] === undefined && errors['limit'] === undefined
                    ? tx('vlans', 'mainSheet.devicesGetTo', { first: r.first, last: r.last })
                    : tx('vlans', 'mainSheet.howManyAddressesTheRouterHandsOut'),
                  ['dhcp.lan.limit'],
                )}
              >
                <Input
                  id="main-limit"
                  inputMode="numeric"
                  className="w-28 tabular"
                  value={lan.limit}
                  aria-invalid={errors['limit'] !== undefined}
                  onChange={(e) => {
                    set({ limit: e.target.value.trim() });
                  }}
                />
              </Field>
              <Field
                id="main-lease"
                label={tx('vlans', 'mainSheet.addressLease')}
                {...explain(tx('vlans', 'mainSheet.howLongADeviceKeepsItsAddress'), ['dhcp.lan.leasetime'])}
              >
                <Select
                  value={lan.leasetime}
                  onValueChange={(leasetime) => {
                    set({ leasetime });
                  }}
                >
                  <SelectTrigger id="main-lease">
                    <SelectValue>{leaseLabel(lan.leasetime)}</SelectValue>
                  </SelectTrigger>
                  <SelectContent>
                    {leaseOptions.map((l) => (
                      <SelectItem key={l.value} value={l.value}>
                        {l.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
            </MoreSettings>
          )}
          <GoLink to={pageLink('clients')} className="mt-3">
            {tx('vlans', 'mainSheet.reserveAnAddressForADevice')}
          </GoLink>
        </section>

        <section className="flex flex-col" aria-labelledby="main-wifi-title">
          <h3 id="main-wifi-title" className="pb-1 text-base font-semibold">
            {tx('menu', 'group.wifi')}
          </h3>
          <div className="divide-y border-t">
            <Field
              id="main-wifi"
              labelHidden
              label={tx('menu', 'group.wifi')}
              {...explain(tx('vlans', 'mainSheet.itsWiFiNamesSetOnThe'), [])}
            >
              <div className="flex min-h-9 flex-wrap items-center gap-1.5">
                {data.main.ssids.length === 0 ? (
                  <span className="text-sm text-muted-foreground">{tx('vlans', 'mainSheet.noWiFiOnIt')}</span>
                ) : (
                  data.main.ssids.map((s) => (
                    <Badge key={s} variant="secondary">
                      <WifiIcon className="size-3" aria-hidden="true" />
                      {s}
                    </Badge>
                  ))
                )}
                <GoLink to={pageLink('wifi')} className="ml-1 text-xs">
                  {tx('vlans', 'mainSheet.namesAndPasswords')}
                </GoLink>
              </div>
            </Field>
          </div>
        </section>

        {moving && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={tx('vlans', 'mainSheet.thisMovesTheRouter')}
            className="lg:col-span-2"
          >
            <p>
              <T ns="vlans" k="mainSheet.afterwardsItAnswersAtAndThisPage" values={{ value: routerUrl(lan.ipaddr) }} />
            </p>
          </Note>
        )}
        <div className="empty:hidden lg:col-span-2">
          <SaveNote warnings={warnings} lockouts={lockouts} />
        </div>
      </div>
      <LockoutDialog
        lockouts={lockouts}
        open={lockoutAsk}
        onCancel={() => {
          setLockoutAsk(false);
        }}
        onConfirm={() => {
          setLockoutAsk(false);
          void save();
        }}
      />
      <Dialog open={asking} onOpenChange={setAsking}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T ns="vlans" k="mainSheet.moveTheRouterTo" values={{ ipaddr: lan.ipaddr }} />
            </DialogTitle>
            <DialogDescription>{tx('vlans', 'mainSheet.everyDeviceLosesItsConnectionForA')}</DialogDescription>
          </DialogHeader>
          {lockouts.length > 0 && (
            <ul className="flex list-disc flex-col gap-1.5 pl-5 text-sm">
              {lockouts.map((l) => (
                <li key={l}>{l}</li>
              ))}
            </ul>
          )}
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setAsking(false);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              onClick={() => {
                void save();
              }}
            >
              {tx('vlans', 'mainSheet.moveTheRouter')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </EditorDialog>
  );
}
