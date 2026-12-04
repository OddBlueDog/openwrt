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
      title="Through a switch or access point"
      summary={trunkSummary(v.vid, tagged)}
      forceOpen={vidError !== undefined}
    >
      <Field
        id={`${at}-vid`}
        label="VLAN ID"
        error={vidError}
        {...explain(
          'The number its traffic carries on a tagged cable: set the same on the switch or access point. 2 to 4094, one per subnet.',
          [`network.${section}.vlan`],
        )}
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
        label="Tagged on"
        {...explain(
          'The ports a managed switch or access point is plugged into. Its traffic leaves them with the VLAN ID on, so one cable carries this subnet beside the others; a plain device there doesn’t see it.',
          [`network.${section}.ports`],
        )}
      >
        <div className="flex flex-col gap-2">
          <div className="flex flex-wrap gap-2" role="group" aria-label="Tagged on">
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
                      ? `${p.label} is in ${taken}’s own bridge`
                      : plugged
                        ? `Devices plugged into ${p.label} join it already, untagged`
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
                  {plugged && <span className="sr-only">: joins it untagged already</span>}
                  {taken !== undefined && <span className="sr-only">: used by {taken}</span>}
                </button>
              );
            })}
          </div>
          <p className="text-xs text-muted-foreground">
            {tagged.length === 0
              ? `Pick the port the switch or access point is plugged into, then set VLAN ${v.vid} tagged on its port to the router.`
              : `On the switch or access point: VLAN ${v.vid}, tagged, on the port its cable to ${portsText(tagged)} is in.`}
          </p>
        </div>
      </Field>
    </MoreSettings>
  );
}
