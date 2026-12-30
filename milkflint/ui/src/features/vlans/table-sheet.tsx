import { tx } from '@/i18n/core';
// LuCI's bridge VLAN table (Network → Interfaces → Devices → br-lan → Bridge
// VLAN filtering), for what the port and network sheets don't cover: each
// VLAN a row, each port a column, each cell not a member, untagged or tagged,
// and whether it's the port's primary VLAN (the one its untagged frames go
// to). Also each VLAN's Local flag, and VLANs added or deleted.
import { PlusIcon, Trash2Icon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorDialog } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { Change } from '@/lib/api/uci';
import { type VlanEntry, withPrimaries } from './bridge';
import { passThrough, type VlanData, vlanName, withoutVlan } from './model';
import { type Member, withMember } from './ports';
import { SaveNote, SheetActions, SheetStatus } from './sheet-parts';
import { useVlanSheet } from './use-vlan-sheet';

type Cell = '-' | 'u' | 'u*' | 't' | 't*';

const CELLS: { value: Cell; label: string }[] = [
  {
    value: '-',
    get label(): string {
      return tx('vlans', 'bridge.notAMember');
    },
  },
  {
    value: 'u',
    get label(): string {
      return tx('vlans', 'bridge.untagged');
    },
  },
  {
    value: 'u*',
    get label(): string {
      return tx('vlans', 'tableSheet.untaggedPrimary');
    },
  },
  {
    value: 't',
    get label(): string {
      return tx('vlans', 'bridge.tagged');
    },
  },
  {
    value: 't*',
    get label(): string {
      return tx('vlans', 'tableSheet.taggedPrimary');
    },
  },
];

function cellOf(m: Member | undefined): Cell {
  if (m === undefined) return '-';
  return `${m.tagged ? 't' : 'u'}${m.pvid ? '*' : ''}` as Cell;
}

function memberOf(c: Cell): Member | undefined {
  return c === '-' ? undefined : { tagged: c.startsWith('t'), pvid: c.endsWith('*') };
}

export function TableSheet({
  data,
  onClose,
  onSubmit,
}: {
  data: VlanData;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const sheet = useVlanSheet(data, (saved) => saved, onSubmit);
  const { values, errors } = sheet;
  const ports = data.l2.ports;
  const setVlans = (vlans: VlanEntry[]): void => {
    sheet.set({ ...values, vlans });
  };
  const bridge = data.l2.bridge?.name ?? 'br-lan';

  return (
    <EditorDialog
      edited={sheet.changes.length > 0}
      title={tx('vlans', 'tableSheet.vLANTable')}
      description={tx('vlans', 'tableSheet.everyVLANOnAndHowEachPort', { bridge })}
      onClose={onClose}
      status={
        <SheetStatus sheet={sheet}>
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              setVlans([...values.vlans, passThrough(values.vlans)]);
            }}
          >
            <PlusIcon /> {tx('vlans', 'tableSheet.addAVLAN')}
          </Button>
        </SheetStatus>
      }
      actions={<SheetActions sheet={sheet} save={tx('common', 'save')} onClose={onClose} />}
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        <p className="text-sm text-muted-foreground">
          {tx('vlans', 'tableSheet.untaggedFramesIntoAPortGoTo')} <span className="font-mono">*</span>
          {tx('vlans', 'tableSheet.aPortTakesOneLocalTheRouter')}
          {bridge}.<span className="italic">ID</span>
          {tx('vlans', 'tableSheet.asANetworkOnItNeeds')}
        </p>
        <div className="relative -mx-6 overflow-x-auto px-6">
          <table className="w-full min-w-max border-separate border-spacing-0 text-sm">
            <thead>
              <tr className="text-left text-xs text-muted-foreground">
                <th scope="col" className="border-b py-2 pr-3 font-medium">
                  VLAN
                </th>
                <th scope="col" className="border-b py-2 pr-3 font-medium">
                  {tx('vlans', 'tableSheet.local')}
                </th>
                {ports.map((p) => (
                  <th key={p.device} scope="col" className="border-b px-1 py-2 font-medium">
                    {p.label}
                  </th>
                ))}
                <th scope="col" className="border-b py-2">
                  <span className="sr-only">{tx('vlans', 'tableSheet.delete')}</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {values.vlans.map((v, j) => {
                const owned = v.owner.kind !== 'none';
                const vidError = errors[`vlans[${String(j)}].vid`];
                const title = vlanName(v, data, values.nets);
                return (
                  <tr key={v.key} className="align-top">
                    <th scope="row" className="border-b py-2 pr-3 text-left font-normal">
                      <div className="flex w-28 flex-col gap-1">
                        <Input
                          aria-label={tx('vlans', 'tableSheet.vLANID', { title })}
                          inputMode="numeric"
                          className="h-8 w-20 tabular"
                          value={v.vid}
                          aria-invalid={vidError !== undefined}
                          onChange={(e) => {
                            setVlans(values.vlans.map((x) => (x.key === v.key ? { ...x, vid: e.target.value.trim() } : x)));
                          }}
                        />
                        <span className="truncate text-xs text-muted-foreground">{title}</span>
                      </div>
                    </th>
                    <td className="border-b py-2 pr-3">
                      {owned ? (
                        // as the section has it: a network on it needs the router there, but LuCI may say otherwise
                        <span
                          className="text-xs text-muted-foreground"
                          title={tx('vlans', 'tableSheet.itsNetworkNeedsTheRouterOnIt')}
                        >
                          {v.local ? tx('vlans', 'subnetSheet.yes') : tx('vlans', 'subnetSheet.no')}
                        </span>
                      ) : (
                        <Switch
                          aria-label={tx('vlans', 'tableSheet.theRouterIsOnIt', { title })}
                          checked={v.local}
                          onCheckedChange={(local) => {
                            setVlans(values.vlans.map((x) => (x.key === v.key ? { ...x, local } : x)));
                          }}
                        />
                      )}
                    </td>
                    {ports.map((p) => {
                      const taken = data.elsewhere[p.device];
                      return (
                        <td key={p.device} className="border-b px-1 py-2">
                          <Select
                            disabled={taken !== undefined}
                            value={cellOf(v.members[p.device])}
                            onValueChange={(c) => {
                              // a port untagged in one VLAN only takes it as primary, marked or not: shown as netifd will have it
                              setVlans(withPrimaries(withMember(values.vlans, v.key, p.device, memberOf(c as Cell))));
                            }}
                          >
                            <SelectTrigger
                              title={taken === undefined ? undefined : tx('vlans', 'portRoles.usedByChangeItInLuCI', { taken })}
                              aria-label={tx('vlans', 'tableSheet.on', {
                                title,
                                label: p.label,
                                value: CELLS.find((c) => c.value === cellOf(v.members[p.device]))?.label ?? '',
                              })}
                              className="h-8 w-[4.5rem] gap-1 px-2 font-mono"
                            >
                              {/* the code alone (LuCI's): the list says what each one means */}
                              <SelectValue>{cellOf(v.members[p.device])}</SelectValue>
                            </SelectTrigger>
                            <SelectContent>
                              {CELLS.map((c) => (
                                <SelectItem key={c.value} value={c.value}>
                                  <span className="w-6 font-mono">{c.value}</span> {c.label}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                        </td>
                      );
                    })}
                    <td className="border-b py-2 pl-1">
                      {!owned && (
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label={tx('vlans', 'tableSheet.delete2', { title })}
                          onClick={() => {
                            sheet.set(withoutVlan(values, v.key));
                          }}
                        >
                          <Trash2Icon />
                        </Button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>

        <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
      </div>
    </EditorDialog>
  );
}
