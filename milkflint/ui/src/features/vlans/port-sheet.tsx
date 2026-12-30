import { formatBitrate } from '@/lib/format';
import { tx } from '@/i18n/core';
// One port's editor: one network for a
// device plugged in there, several networks on one cable (a trunk) for a
// managed switch or access point, or nothing. A port set up in LuCI's own
// way is shown as that, with the table to change it.
import { CableIcon, CircleOffIcon, InfoIcon, NetworkIcon, TableIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { EditorDialog } from '@/components/editor-sheet';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { ChoiceCards, type ChoiceOption } from '@/components/page-kit';
import { Button } from '@/components/ui/button';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { Change } from '@/lib/api/uci';
import { cn } from '@/lib/utils';
import type { PortLink } from './api';
import { mainVlan, type PortInfo } from './bridge';
import { type VlanData, type VlanForm, vlanName } from './model';
import { type PortView, portView, withPortView } from './ports';
import { SaveNote, SheetActions, SheetStatus } from './sheet-parts';
import { useVlanSheet } from './use-vlan-sheet';

type Mode = 'access' | 'trunk' | 'off';

const modes: ChoiceOption<Mode>[] = [
  {
    value: 'access',
    get label(): string {
      return tx('vlans', 'portSheet.oneNetwork');
    },
    get hint(): string {
      return tx('vlans', 'portSheet.forAComputerACameraAPrinter');
    },
    icon: CableIcon,
  },
  {
    value: 'trunk',
    get label(): string {
      return tx('vlans', 'portSheet.severalNetworks');
    },
    get hint(): string {
      return tx('vlans', 'portSheet.aTrunkForAManagedSwitchOr');
    },
    icon: NetworkIcon,
  },
  {
    value: 'off',
    get label(): string {
      return tx('vlans', 'model.notUsed');
    },
    get hint(): string {
      return tx('vlans', 'portSheet.nothingOnThisPortReachesAnyNetwork');
    },
    icon: CircleOffIcon,
  },
];

/** The networks a port can carry: every VLAN (each subnet has one, ports or not). */
function choices(d: VlanData, f: VlanForm): { key: string; label: string; vid: string | undefined }[] {
  return f.vlans.map((v) => ({ key: v.key, label: vlanName(v, d, f.nets), vid: v.vid }));
}

export function PortSheet({
  data,
  port,
  links,
  onClose,
  onSubmit,
  onTable,
}: {
  data: VlanData;
  port: PortInfo;
  links: Readonly<Record<string, PortLink>> | undefined;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  onTable: () => void;
}): ReactElement {
  const sheet = useVlanSheet(data, (saved) => saved, onSubmit, { links });
  const { values } = sheet;
  const view = portView(port.device, values.vlans);
  const options = choices(data, values);
  const main = mainVlan(values.vlans);
  const link = links?.[port.device];
  const taken = data.elsewhere[port.device];
  const label = (key: string): string => {
    const o = options.find((x) => x.key === key);
    if (o === undefined) return key;
    return o.vid === undefined
      ? tx('vlans', 'portSheet.getsAVLAN', { label: o.label })
      : tx('vlans', 'portSheet.vLAN', { label: o.label, vid: o.vid });
  };

  /** the form with the port as `next` */
  const setView = (next: PortView): void => {
    sheet.set({ ...values, vlans: withPortView(values.vlans, port.device, next) });
  };
  // a trunk with nothing tagged yet reads back as one network: the choice is kept here until it has
  const [chosen, setChosen] = useState<Mode>();
  const mode: Mode | undefined = chosen ?? (view.mode === 'custom' ? undefined : view.mode);
  const trunk = view.mode === 'trunk' ? view : { native: view.mode === 'access' ? view.vlan : undefined, tagged: [] as string[] };
  const pick = (m: Mode): void => {
    setChosen(m);
    if (m === 'off') setView({ mode: 'off' });
    else if (m === 'access') setView({ mode: 'access', vlan: trunk.native ?? main?.key ?? '' });
    else setView({ mode: 'trunk', native: trunk.native ?? main?.key, tagged: trunk.tagged });
  };

  return (
    <EditorDialog
      size="md"
      edited={sheet.changes.length > 0}
      title={port.label}
      description={
        link?.up === true
          ? tx('vlans', 'portSheet.connectedPort', {
              value: link.mbit === undefined ? '' : tx('vlans', 'portSheet.atSpeed', { rate: formatBitrate(link.mbit * 1e6) }),
              device: port.device,
            })
          : tx('vlans', 'portSheet.nothingPluggedInPort', { device: port.device })
      }
      onClose={onClose}
      status={<SheetStatus sheet={sheet} />}
      actions={<SheetActions sheet={sheet} save={tx('common', 'save')} onClose={onClose} />}
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        {taken !== undefined ? (
          <Note tone="info" icon={<InfoIcon />} title={tx('vlans', 'portPicker.usedBy', { taken })}>
            <p>{tx('vlans', 'portSheet.itsInABridgeOfItsOwn')}</p>
          </Note>
        ) : mode === undefined ? (
          <Note tone="info" icon={<TableIcon />} title={tx('vlans', 'portSheet.setUpInLuCIsOwnWay')}>
            <p>{tx('vlans', 'portSheet.itTakesUntaggedFramesIntoMoreThan')}</p>
            <Button variant="outline" size="sm" className="mt-2" onClick={onTable}>
              <TableIcon /> {tx('vlans', 'portSheet.openTheTable')}
            </Button>
          </Note>
        ) : (
          <ChoiceCards label={tx('vlans', 'portSheet.whatItCarries')} value={mode} options={modes} columns={3} onChange={pick} />
        )}

        {taken === undefined && mode === 'access' && view.mode === 'access' && (
          <div className="divide-y border-t">
            <Field
              id={`${port.device}-net`}
              label={tx('vlans', 'portSheet.network')}
              {...explain(tx('vlans', 'portSheet.devicesPluggedInHereAreOnThis'), [])}
            >
              <Select
                value={view.vlan}
                onValueChange={(vlan) => {
                  setView({ mode: 'access', vlan });
                }}
              >
                <SelectTrigger id={`${port.device}-net`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {options.map((o) => (
                    <SelectItem key={o.key} value={o.key}>
                      {label(o.key)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
          </div>
        )}

        {taken === undefined && mode === 'trunk' && (
          <div className="divide-y border-t">
            <Field
              id={`${port.device}-native`}
              label={tx('vlans', 'bridge.untagged')}
              {...explain(tx('vlans', 'portSheet.framesWithoutAVLANTagAPlain'), [])}
            >
              <Select
                value={trunk.native ?? '-'}
                onValueChange={(k) => {
                  const native = k === '-' ? undefined : k;
                  setView({ mode: 'trunk', native, tagged: trunk.tagged.filter((t) => t !== native) });
                }}
              >
                <SelectTrigger id={`${port.device}-native`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="-">{tx('vlans', 'portSheet.noneTaggedFramesOnly')}</SelectItem>
                  {options.map((o) => (
                    <SelectItem key={o.key} value={o.key}>
                      {label(o.key)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field
              id={`${port.device}-tagged`}
              label={tx('vlans', 'bridge.tagged')}
              {...explain(tx('vlans', 'portSheet.eachOnesFramesCarryItsVLANID'), [])}
            >
              <div className="flex flex-wrap gap-2" role="group" aria-label={tx('vlans', 'portSheet.taggedNetworks')}>
                {options
                  .filter((o) => o.key !== trunk.native)
                  .map((o) => {
                    const on = trunk.tagged.includes(o.key);
                    return (
                      <button
                        key={o.key}
                        type="button"
                        aria-pressed={on}
                        onClick={() => {
                          setView({
                            mode: 'trunk',
                            native: trunk.native,
                            tagged: on ? trunk.tagged.filter((t) => t !== o.key) : [...trunk.tagged, o.key],
                          });
                        }}
                        className={cn(
                          'h-9 cursor-pointer rounded-lg border px-3 text-sm transition-colors duration-fast',
                          on
                            ? 'border-primary bg-primary-subtle font-medium text-primary-subtle-foreground'
                            : 'bg-card text-muted-foreground hover:bg-accent hover:text-foreground',
                        )}
                      >
                        {label(o.key)}
                      </button>
                    );
                  })}
              </div>
            </Field>
          </div>
        )}

        <SaveNote warnings={sheet.warnings} lockouts={sheet.lockouts} />
      </div>
    </EditorDialog>
  );
}
