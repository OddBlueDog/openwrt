import { tx } from '@/i18n/core';
// Subnets & VLANs: networks of their own for different kinds of devices, and
// the Wi-Fi names and ports that lead to each. Three tabs: Subnets (the main
// network, the guest networks, the subnets made here and in LuCI, a box each,
// a dialog to change one or add one), the map of how they join up, and VLANs
// for finer control (which port carries which VLAN ID, each port's own,
// LuCI's table). Every dialog saves at once, the network and the switch side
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
import { reconcile } from '@/lib/api/owned';
import { tabFrom, tabLink, useSubPath } from '@/lib/router';
import { lanQueries } from '../lan/queries';
import type { ExtraId } from '../networks';
import { useWed } from '../tuning/use-wed';
import { isGuestNetwork } from '../wifi-guest/guest';
import { needsFiltering, type PortInfo } from './bridge';
import { pairRows, switchWanted } from './discovery';
import { DiscoveryCard } from './discovery-card';
import { LuciSheet } from './luci-sheet';
import { MainSheet } from './main-sheet';
import { MapTab } from './map-tab';
import { passThrough, saveChanges, toForm, type VlanForm, vlanName, withoutNetwork } from './model';
import { PortSheet } from './port-sheet';
import { RemoveDialog } from './remove-dialog';
import { vlanQueries } from './queries';
import { SubnetSheet } from './subnet-sheet';
import { devicesOn, networkNames, subnetRows, type SubnetTarget } from './subnets';
import { SubnetsTab } from './subnets-tab';
import { type SubnetsTab as Tab, subnetTabs } from './tabs';
import { TableSheet } from './table-sheet';
import { mapLines, vlanTints } from './views';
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
  const openTarget = (t: SubnetTarget): void => {
    if (t.kind === 'net') setOpen({ kind: 'net', id: t.id, added: undefined });
    else if (t.kind === 'vlan') setOpen({ kind: 'vlan', key: t.key, start: (saved) => saved });
    else setOpen(t);
  };
  const openPort = (port: PortInfo): void => {
    setOpen({ kind: 'port', port });
  };
  const freeId = data.freeIds[0];
  const luci = open?.kind === 'luci' ? data.luci.find((l) => l.name === open.name) : undefined;
  const bridge = data.l2.bridge;
  const filtering = needsFiltering(form.vlans);
  const tints = vlanTints(form.vlans);

  return (
    <>
      <PageHeader
        title={tx('vlans', 'page.subnetsVLANs')}
        description={tx('vlans', 'page.networksOfTheirOwnForDifferentKinds')}
        status={`${tx('vlans', 'page.subnetCount', { count: rows.length })} · ${
          bridge === undefined
            ? tx('vlans', 'page.wiFiOnly')
            : filtering
              ? tx('vlans', 'page.vLANFilteringOn', { name: bridge.name })
              : tx('vlans', 'page.noVLANFiltering')
        }`}
      />
      <Tabs
        label={tx('vlans', 'page.subnetsVLANs')}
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
          ports={data.l2.ports}
          tints={tints}
          devices={devices}
          canAdd={freeId !== undefined}
          showStarts={!data.nets.some((n) => !isGuestNetwork(n.id))}
          onOpen={(r) => {
            openTarget(r.target);
          }}
          onAdd={(kind) => {
            const id = kind === 'visitors' ? data.freeGuestIds[0] : freeId;
            if (id !== undefined) setOpen({ kind: 'net', id, added: kind });
          }}
        >
          {rows.length > 1 && (
            <DiscoveryCard
              on={data.discovery.on}
              pairs={pairRows(
                data.discovery.links,
                networkNames(rows),
                data.nets.map((n) => ({ id: n.id, fromLan: n.zoneFixed ? undefined : n.form.fromLan })),
                data.ctx.forwardAll,
              )}
              onSwitch={(on) => {
                void apply(reconcile([switchWanted(on)], [], data.present));
              }}
              onEdit={(id) => {
                openTarget({ kind: 'net', id });
              }}
            />
          )}
        </SubnetsTab>
      </TabPanel>
      <TabPanel prefix="subnets" id="map" value={tab}>
        <MapTab
          lines={mapLines(rows, form.vlans, data.l2.ports, name)}
          ports={data.l2.ports}
          devices={devices}
          onOpen={openTarget}
          onPort={openPort}
        />
      </TabPanel>
      <TabPanel prefix="subnets" id="vlans" value={tab}>
        <VlansTab
          l2={data.l2}
          vlans={form.vlans}
          tints={tints}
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
          onPort={openPort}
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
