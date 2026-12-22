// The main network's sheet: the router's
// address and the addresses it hands out (the same settings LAN & DHCP
// edits, saved the same way), its VLAN ID shown fixed (1, unless the VLANs
// tab changed it for a switch that expects another), its Wi-Fi names and
// the ports devices plug into. One save writes the address and the ports
// together. A new address moves the router, after asking, and this page goes
// with it; the sheet stays open until the move went through.
import { evaluate } from '@tanstack/react-form';
import { LockIcon, TriangleAlertIcon, WifiIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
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
    ...(saved.dhcp && !lan.dhcp
      ? [
          'Devices that join your main network get no address unless another DHCP server is on it; ones with an address keep it until it runs out.',
        ]
      : []),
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
      label: `/${p} · ${netmaskOf(Number(p))} · ${hostCount(Number(p)).toLocaleString('en-GB')} addresses`,
    })),
    ...((prefixes as readonly string[]).includes(lan.prefix) ? [] : [{ value: lan.prefix, label: `/${lan.prefix}` }]),
  ];
  const leaseOptions = [
    ...leaseTimes.map((t) => ({ value: t.value, label: t.label })),
    ...(leaseTimes.some((t) => t.value === lan.leasetime) ? [] : [{ value: lan.leasetime, label: lan.leasetime }]),
  ];

  return (
    <EditorSheet
      title="Main network"
      description={`Your own devices’ network. This page answers at ${routerUrl(saved.ipaddr)}`}
      onClose={onClose}
      status={<SheetStatus sheet={{ ...sheet, failed, firstError }} />}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            disabled={firstError !== undefined || busy || (sheet.changes.length === 0 && !lanChanged)}
            onClick={() => {
              if (moving) setAsking(true);
              else if (lockouts.length > 0) setLockoutAsk(true);
              else void save();
            }}
          >
            {moving ? 'Save and move' : 'Save'}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-7 px-6 py-5">
        <section className="flex flex-col" aria-labelledby="main-addresses">
          <h3 id="main-addresses" className="pb-1 text-base font-semibold">
            Addresses
          </h3>
          <div className="divide-y border-t">
            <Field
              id="main-ip"
              label="Router address"
              error={errors['ipaddr']}
              {...explain('Where you open these pages, and your devices’ gateway. A new one moves the router.', [
                'network.lan.ipaddr',
              ])}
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
              label="Size"
              {...explain('How many addresses it has. A larger one fits more devices; changing it moves the router too.', [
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
              label="Hand out addresses"
              status={
                lan.relay === true || lan.customRelay === true ? (
                  <GoLink to={pageLink('lan')}>DHCP relay settings</GoLink>
                ) : undefined
              }
              {...explain(
                'The router gives your devices their addresses (DHCP). Off, each needs a fixed one, or another DHCP server.',
                ['dhcp.lan.ignore'],
              )}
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
              label="VLAN ID"
              status="Changed only on the VLANs tab"
              {...explain(
                'Fixed here, so nothing on this page can move it by mistake. A managed switch that expects another number for it: change it on the VLANs tab.',
                ['network.lan.device'],
              )}
            >
              <span className="inline-flex h-9 items-center gap-1.5 text-sm font-medium tabular">
                <LockIcon className="size-3.5 text-muted-foreground" aria-hidden="true" />
                {main?.vid ?? '1'}
              </span>
            </Field>
          </div>
          {lan.dhcp && lan.customRelay !== true && (
            <MoreSettings
              title="Addresses it hands out"
              summary={moreSummary(lan)}
              forceOpen={errors['start'] !== undefined || errors['limit'] !== undefined}
            >
              <Field
                id="main-start"
                label="First address"
                error={errors['start']}
                {...explain('Counted from the network’s start: 100 is .100 on a /24.', ['dhcp.lan.start'])}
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
                label="How many"
                error={errors['limit']}
                {...explain(
                  r !== undefined && errors['start'] === undefined && errors['limit'] === undefined
                    ? `Devices get ${r.first} to ${r.last}.`
                    : 'How many addresses the router hands out.',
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
                label="Address lease"
                {...explain('How long a device keeps its address without checking in.', ['dhcp.lan.leasetime'])}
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
            Reserve an address for a device
          </GoLink>
        </section>

        <section className="flex flex-col gap-3" aria-labelledby="main-join">
          <div>
            <h3 id="main-join" className="text-base font-semibold">
              How devices join
            </h3>
            <p className="text-xs text-muted-foreground">Your Wi-Fi, and every port no other subnet has.</p>
          </div>
          <div className="divide-y border-t">
            <Field id="main-wifi" label="Wi-Fi" {...explain('Its Wi-Fi names, set on the Wi-Fi page.', [])}>
              <div className="flex min-h-9 flex-wrap items-center gap-1.5">
                {data.main.ssids.length === 0 ? (
                  <span className="text-sm text-muted-foreground">No Wi-Fi on it</span>
                ) : (
                  data.main.ssids.map((s) => (
                    <Badge key={s} variant="secondary">
                      <WifiIcon className="size-3" aria-hidden="true" />
                      {s}
                    </Badge>
                  ))
                )}
                <GoLink to={pageLink('wifi')} className="ml-1 text-xs">
                  Names and passwords
                </GoLink>
              </div>
            </Field>
          </div>
          {data.l2.bridge !== undefined && main !== undefined && (
            <div className="flex flex-col gap-2 border-t pt-3.5">
              <div className="flex flex-wrap items-baseline justify-between gap-x-3">
                <span className="text-sm font-medium">Ports</span>
                <span className="text-xs text-muted-foreground">Devices plugged into a chosen port are on it.</span>
              </div>
              <PortPicker
                label="Ports for the main network"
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
              <p className="text-xs text-muted-foreground">
                A port taken off is left unused. To give one to another subnet, choose it in that subnet’s sheet.
              </p>
            </div>
          )}
        </section>

        {moving && (
          <Note tone="warning" icon={<TriangleAlertIcon />} title="This moves the router">
            <p>
              Afterwards it answers at {routerUrl(lan.ipaddr)}, and this page continues there. Every device on the main network
              reconnects and gets a new address.
            </p>
          </Note>
        )}
        <SaveNote warnings={warnings} lockouts={lockouts} />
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
            <DialogTitle>Move the router to {lan.ipaddr}?</DialogTitle>
            <DialogDescription>
              Every device loses its connection for a moment and gets a new address. This page continues at the new address. If
              your device can’t reach it there, unplug and replug its cable or rejoin the Wi-Fi, or restart the router: there’s no
              need to reset it.
            </DialogDescription>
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
              Cancel
            </Button>
            <Button
              onClick={() => {
                void save();
              }}
            >
              Move the router
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </EditorSheet>
  );
}
