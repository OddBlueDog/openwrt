// LuCI's bridge VLAN table (Network → Interfaces → Devices → br-lan → Bridge
// VLAN filtering), for what the port and network sheets don't cover: each
// VLAN a row, each port a column, each cell not a member, untagged or tagged,
// and whether it's the port's primary VLAN (the one its untagged frames go
// to). Also each VLAN's Local flag, and VLANs added or deleted.
import { PlusIcon, Trash2Icon } from 'lucide-react';
import type { ReactElement } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { Change } from '@/lib/api/uci';
import type { VlanEntry } from './bridge';
import { passThrough, type VlanData, vlanName, withoutVlan } from './model';
import { type Member, withMember } from './ports';
import { SaveNote, SheetActions, SheetStatus } from './sheet-parts';
import { useVlanSheet } from './use-vlan-sheet';

type Cell = '-' | 'u' | 'u*' | 't' | 't*';

const CELLS: { value: Cell; label: string }[] = [
  { value: '-', label: 'Not a member' },
  { value: 'u', label: 'Untagged' },
  { value: 'u*', label: 'Untagged, primary' },
  { value: 't', label: 'Tagged' },
  { value: 't*', label: 'Tagged, primary' },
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
    <EditorSheet
      title="VLAN table"
      description={`Every VLAN on ${bridge} and how each port carries it, as LuCI shows it under Bridge VLAN filtering.`}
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
            <PlusIcon /> Add a VLAN
          </Button>
        </SheetStatus>
      }
      actions={<SheetActions sheet={sheet} save="Save" onClose={onClose} />}
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        <p className="text-sm text-muted-foreground">
          Untagged frames into a port go to its primary VLAN (LuCI’s <span className="font-mono">*</span>); a port takes one.
          Local: the router is on the VLAN, with a device for it ({bridge}.<span className="italic">ID</span>), as a network on it
          needs.
        </p>
        <div className="-mx-6 overflow-x-auto px-6">
          <table className="w-full min-w-max border-separate border-spacing-0 text-sm">
            <thead>
              <tr className="text-left text-xs text-muted-foreground">
                <th scope="col" className="border-b py-2 pr-3 font-medium">
                  VLAN
                </th>
                <th scope="col" className="border-b py-2 pr-3 font-medium">
                  Local
                </th>
                {ports.map((p) => (
                  <th key={p.device} scope="col" className="border-b px-1 py-2 font-medium">
                    {p.label}
                  </th>
                ))}
                <th scope="col" className="border-b py-2">
                  <span className="sr-only">Delete</span>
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
                          aria-label={`${title}: VLAN ID`}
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
                        <span className="text-xs text-muted-foreground" title="Its network needs the router on it">
                          {v.local ? 'Yes' : 'No'}
                        </span>
                      ) : (
                        <Switch
                          aria-label={`${title}: the router is on it`}
                          checked={v.local}
                          onCheckedChange={(local) => {
                            setVlans(values.vlans.map((x) => (x.key === v.key ? { ...x, local } : x)));
                          }}
                        />
                      )}
                    </td>
                    {ports.map((p) => (
                      <td key={p.device} className="border-b px-1 py-2">
                        <Select
                          value={cellOf(v.members[p.device])}
                          onValueChange={(c) => {
                            setVlans(withMember(values.vlans, v.key, p.device, memberOf(c as Cell)));
                          }}
                        >
                          <SelectTrigger
                            aria-label={`${title} on ${p.label}: ${CELLS.find((c) => c.value === cellOf(v.members[p.device]))?.label ?? ''}`}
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
                    ))}
                    <td className="border-b py-2 pl-1">
                      {!owned && (
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label={`Delete ${title}`}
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
    </EditorSheet>
  );
}
