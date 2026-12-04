// Subnets & VLANs: networks of their own for different kinds of devices, and
// the Wi-Fi names and ports that lead to each. Two tabs: Subnets (the main
// network, the guest networks, the subnets made here
// and in LuCI, a row each, a sheet to change one or add one), and VLANs for
// finer control (each VLAN ID and its ports, each port's sheet, LuCI's
// table). Every sheet saves at once, the network and the switch side
// together, so the network restarts once.
import { useSuspenseQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { type ReactElement, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { useLive } from '@/lib/query/use-live';
import { tabFrom, tabLink, useSubPath } from '@/lib/router';
import { lanQueries } from '../lan/queries';
import type { ExtraId } from '../networks';
import { useWed } from '../tuning/use-wed';
import { isGuestNetwork } from '../wifi-guest/guest';
import { needsFiltering, type PortInfo } from './bridge';
import { LuciSheet } from './luci-sheet';
import { MainSheet } from './main-sheet';
import { passThrough, saveChanges, toForm, type VlanForm, vlanName, withoutNetwork } from './model';
import { PortSheet } from './port-sheet';
import { RemoveDialog } from './remove-dialog';
import { vlanQueries } from './queries';
import { SubnetSheet } from './subnet-sheet';
import { devicesOn, type SubnetRow, subnetRows } from './subnets';
import { SubnetsTab } from './subnets-tab';
import { type SubnetsTab as Tab, subnetTabs } from './tabs';
import { TableSheet } from './table-sheet';
import { VlanSheet } from './vlan-sheet';
import { VlansTab } from './vlans-tab';
import type { Kind } from './vnet';

export function SubnetsPage(): ReactElement {
  return (
    <PageBoundary>
      <Subnets />
    </PageBoundary>
  );
}

type Open =
  | { kind: 'main' }
  | { kind: 'net'; id: ExtraId; added: Kind | undefined }
  | { kind: 'vlan'; key: string; start: (saved: VlanForm) => VlanForm }
  | { kind: 'luci'; name: string }
  | { kind: 'port'; port: PortInfo }
  | { kind: 'table' };

function Subnets(): ReactElement {
  const navigate = useNavigate();
  const tab = tabFrom(useSubPath(), subnetTabs, 'subnets');
  const { data } = useSuspenseQuery(vlanQueries.settings());
  const { data: lan } = useSuspenseQuery(lanQueries.settings());
  const live = useLive(vlanQueries.live()).data;
  const leases = useLive(vlanQueries.leases()).data;
  const { state, apply, applyAndMove } = useApply();
  const [open, setOpen] = useState<Open>();
  const [removing, setRemoving] = useState<ExtraId>();
  // a speed limit can't run beside hardware offloading (WED): a save that sets one turns WED off
  const wed = useWed();
  const form = toForm(data);
  const rows = subnetRows(data, form);
  const devices = leases === undefined ? undefined : devicesOn(rows, leases);
  const name = (key: string): string => {
    const v = form.vlans.find((x) => x.key === key);
    return v === undefined ? key : vlanName(v, data, form.nets);
  };
  const close = (): void => {
    setOpen(undefined);
  };
  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setOpen(undefined);
    return undefined;
  };
  const openRow = (r: SubnetRow): void => {
    const t = r.target;
    if (t.kind === 'net') setOpen({ kind: 'net', id: t.id, added: undefined });
    else if (t.kind === 'vlan') setOpen({ kind: 'vlan', key: t.key, start: (saved) => saved });
    else setOpen(t);
  };
  const freeId = data.freeIds[0];
  const luci = open?.kind === 'luci' ? data.luci.find((l) => l.name === open.name) : undefined;
  const bridge = data.l2.bridge;
  const filtering = needsFiltering(form.vlans);

  return (
    <>
      <PageHeader
        title="Subnets & VLANs"
        description="Networks of their own for different kinds of devices, and the Wi-Fi names and Ethernet ports that lead to each."
        status={`${String(rows.length)} ${rows.length === 1 ? 'subnet' : 'subnets'} · ${
          bridge === undefined ? 'Wi-Fi only' : filtering ? `VLAN filtering on ${bridge.name}` : 'no VLAN filtering'
        }`}
      />
      <Tabs
        label="Subnets & VLANs"
        prefix="subnets"
        items={subnetTabs}
        value={tab}
        onChange={(t: Tab) => {
          void navigate(tabLink('subnets', t, 'subnets'));
        }}
        className="mb-5"
      />
      <ApplyStatus state={state} />
      <TabPanel prefix="subnets" id="subnets" value={tab}>
        <SubnetsTab
          rows={rows}
          devices={devices}
          canAdd={freeId !== undefined}
          showStarts={!data.nets.some((n) => !isGuestNetwork(n.id))}
          onOpen={openRow}
          onAdd={(kind) => {
            const id = kind === 'visitors' ? data.freeGuestIds[0] : freeId;
            if (id !== undefined) setOpen({ kind: 'net', id, added: kind });
          }}
        />
      </TabPanel>
      <TabPanel prefix="subnets" id="vlans" value={tab}>
        <VlansTab
          l2={data.l2}
          vlans={form.vlans}
          filtering={filtering}
          name={name}
          links={live?.links}
          elsewhere={data.elsewhere}
          onVlan={(v) => {
            setOpen({ kind: 'vlan', key: v.key, start: (saved) => saved });
          }}
          onAdd={() => {
            const p = passThrough(form.vlans);
            setOpen({ kind: 'vlan', key: p.key, start: (saved) => ({ ...saved, vlans: [...saved.vlans, p] }) });
          }}
          onPort={(port) => {
            setOpen({ kind: 'port', port });
          }}
          onTable={() => {
            setOpen({ kind: 'table' });
          }}
        />
      </TabPanel>

      {open?.kind === 'main' && (
        <MainSheet
          data={data}
          lan={lan}
          links={live?.links}
          onClose={close}
          onSubmit={submit}
          onMove={async (changes, url) => {
            const end = await applyAndMove(changes, url);
            if (end.phase === 'failed') return end.message;
            setOpen(undefined);
            return undefined;
          }}
        />
      )}
      {open?.kind === 'net' && (
        <SubnetSheet
          key={open.id}
          data={data}
          id={open.id}
          added={open.added}
          links={live?.links}
          onClose={close}
          onSubmit={submit}
          onRemove={() => {
            setRemoving(open.id);
          }}
          onKind={(kind) => {
            const id = kind === 'visitors' ? data.freeGuestIds[0] : data.freeIds[0];
            if (id !== undefined) setOpen({ kind: 'net', id, added: kind });
          }}
          wed={{ on: wed.on, offChanges: () => wed.offChanges() }}
        />
      )}
      {open?.kind === 'vlan' && (
        <VlanSheet
          key={open.key}
          data={data}
          start={open.start}
          vkey={open.key}
          links={live?.links}
          onClose={close}
          onSubmit={submit}
        />
      )}
      {luci !== undefined && <LuciSheet subnet={luci} onClose={close} />}
      {open?.kind === 'port' && (
        <PortSheet
          key={open.port.device}
          data={data}
          port={open.port}
          links={live?.links}
          onClose={close}
          onSubmit={submit}
          onTable={() => {
            setOpen({ kind: 'table' });
          }}
        />
      )}
      {open?.kind === 'table' && <TableSheet data={data} onClose={close} onSubmit={submit} />}

      <RemoveDialog
        data={data}
        id={removing}
        links={live?.links}
        onCancel={() => {
          setRemoving(undefined);
        }}
        onRemove={() => {
          const id = removing;
          setRemoving(undefined);
          if (id === undefined) return;
          setOpen(undefined);
          void apply(saveChanges(withoutNetwork(form, id), form, data));
        }}
      />
    </>
  );
}
