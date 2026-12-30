import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A subnet carried to a managed switch or access point: its VLAN ID and the
// ports that carry it tagged, beside whatever else they carry (one cable,
// several subnets). Folded under the sheet's other ways in, as most homes
// never need it; the fold's line says what's set.
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Input } from '@/components/ui/input';
import { cn } from '@/lib/utils';
import type { PortInfo, VlanEntry } from './bridge';
import { taggedPorts, withTagged } from './model';
import { roleOf } from './ports';
import { portsText, trunkSummary } from './subnets';

export function TrunkFields({
  at,
  ports,
  vlans,
  vkey,
  vidError,
  section,
  elsewhere,
  onChange,
}: {
  /** the fields' id prefix */
  at: string;
  ports: readonly PortInfo[];
  vlans: readonly VlanEntry[];
  vkey: string;
  vidError: string | undefined;
  /** its bridge-vlan section, for "Why?" */
  section: string;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onChange: (vlans: VlanEntry[]) => void;
}): ReactElement | null {
  const v = vlans.find((x) => x.key === vkey);
  if (v === undefined) return null;
  const order = ports.map((p) => p.device);
  const tagged = taggedPorts(vlans, vkey, order).map((d) => ports.find((p) => p.device === d)?.label ?? d);
  return (
    <MoreSettings
      title={tx('vlans', 'trunkFields.throughASwitchOrAccessPoint')}
      summary={trunkSummary(v.vid, tagged)}
      forceOpen={vidError !== undefined}
    >
      <Field
        id={`${at}-vid`}
        label={tx('vlans', 'mainSheet.vLANID')}
        error={vidError}
        {...explain(tx('vlans', 'trunkFields.theNumberItsTrafficCarriesOnA'), [`network.${section}.vlan`])}
      >
        <Input
          id={`${at}-vid`}
          inputMode="numeric"
          className="w-28 tabular"
          value={v.vid}
          aria-invalid={vidError !== undefined}
          onChange={(e) => {
            const vid = e.target.value.trim();
            onChange(vlans.map((x) => (x.key === vkey ? { ...x, vid } : x)));
          }}
        />
      </Field>
      <Field
        id={`${at}-tagged`}
        label={tx('vlans', 'trunkFields.taggedOn')}
        {...explain(tx('vlans', 'trunkFields.thePortsAManagedSwitchOrAccess'), [`network.${section}.ports`])}
      >
        <div className="flex flex-col gap-2">
          <div className="flex flex-wrap gap-2" role="group" aria-label={tx('vlans', 'trunkFields.taggedOn')}>
            {ports.map((p) => {
              const role = roleOf(vlans, vkey, p.device);
              const on = role === 'tagged';
              const plugged = role === 'untagged';
              const taken = elsewhere[p.device];
              return (
                <button
                  key={p.device}
                  type="button"
                  aria-pressed={on}
                  disabled={plugged || taken !== undefined}
                  title={
                    taken !== undefined
                      ? tx('vlans', 'trunkFields.isInSOwnBridge', { label: p.label, taken })
                      : plugged
                        ? tx('vlans', 'trunkFields.devicesPluggedIntoJoinItAlreadyUntagged', { label: p.label })
                        : undefined
                  }
                  onClick={() => {
                    onChange(withTagged(vlans, vkey, p.device, !on));
                  }}
                  className={cn(
                    'h-9 cursor-pointer rounded-lg border px-3 text-sm transition-colors duration-fast disabled:cursor-not-allowed disabled:border-dashed disabled:text-muted-foreground',
                    on
                      ? 'border-primary bg-primary-subtle font-medium text-primary-subtle-foreground'
                      : 'bg-card text-muted-foreground hover:bg-accent hover:text-foreground disabled:hover:bg-card',
                  )}
                >
                  {p.label}
                  {plugged && <span className="sr-only">{tx('vlans', 'trunkFields.joinsItUntaggedAlready')}</span>}
                  {taken !== undefined && (
                    <span className="sr-only">
                      <T ns="vlans" k="trunkFields.usedBy" values={{ taken }} />
                    </span>
                  )}
                </button>
              );
            })}
          </div>
          <p className="text-xs text-muted-foreground">
            {tagged.length === 0
              ? tx('vlans', 'trunkFields.pickThePortTheSwitchOrAccess', { vid: v.vid })
              : tx('vlans', 'trunkFields.onTheSwitchOrAccessPointVLAN', { vid: v.vid, value: portsText(tagged) })}
          </p>
        </div>
      </Field>
    </MoreSettings>
  );
}
