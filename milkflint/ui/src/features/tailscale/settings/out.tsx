// The settings of the blocks that let home out: which networks, whose
// addresses other sites see, and which exit node.
import { type ReactElement, useId } from 'react';
import { Field } from '@/components/field';
import { SearchSelect } from '@/components/search-select';
import { Switch } from '@/components/ui/switch';
import { explain } from '@/components/explain';
import { useLive } from '@/lib/query/use-live';
import { AUTO, type ExitNode, uciOption } from '../model';
import { NetworkPicks } from '../parts';
import { tailscaleQueries } from '../queries';
import type { PartProps } from './part';

function Toggle({
  label,
  text,
  option,
  checked,
  error,
  onChange,
}: {
  label: string;
  text: string;
  option: string;
  checked: boolean;
  error?: string | undefined;
  onChange: (on: boolean) => void;
}): ReactElement {
  const id = useId();
  return (
    <Field trailing id={id} label={label} error={error} className="py-0" {...explain(text, [option])}>
      <Switch
        id={id}
        checked={checked}
        aria-invalid={error === undefined ? undefined : true}
        aria-describedby={error === undefined ? undefined : `${id}-error`}
        onCheckedChange={onChange}
      />
    </Field>
  );
}

export function ReachSettings({ form, data, errors, set }: PartProps): ReactElement {
  return (
    <NetworkPicks
      label="Who can reach it"
      networks={data.networks}
      value={form.reachNets}
      error={errors['reachNets']}
      onChange={(reachNets) => {
        set({ reachNets });
      }}
    />
  );
}

export function RoutesSettings({ form, errors, set }: PartProps): ReactElement {
  return (
    <Toggle
      label="Show devices’ own addresses"
      text="Other sites see which device at home is asking, rather than this router. The other site’s router has to accept this home’s networks for replies to find their way back, so share them too."
      option={uciOption('keepAddresses')}
      checked={form.keepAddresses}
      error={errors['keepAddresses']}
      onChange={(keepAddresses) => {
        set({ keepAddresses });
      }}
    />
  );
}

/** An exit node in the list: its name, and where it is for a VPN provider's. */
function nodeLabel(n: ExitNode): string {
  const place = [n.city, n.country].filter((x) => x !== null).join(', ');
  return `${place === '' ? n.name : place}${n.online ? '' : ' (offline)'}`;
}

export function ExitSettings({ form, data, status, errors, set }: PartProps): ReactElement {
  const id = useId();
  const nodes = useLive({ ...tailscaleQueries.exitNodes(), enabled: status?.state === 'running' }).data;
  const known = form.exitNode === '' || form.exitNode === AUTO || nodes?.some((n) => n.address === form.exitNode) === true;
  const options = [
    { value: AUTO, label: 'The best one, as Tailscale picks' },
    // the one in use stays in the list while the tailnet doesn't offer it
    ...(known ? [] : [{ value: form.exitNode, label: form.exitName === '' ? form.exitNode : form.exitName }]),
    ...(nodes ?? []).map((n) => ({ value: n.address, label: nodeLabel(n), keywords: `${n.name} ${n.address}` })),
  ];
  return (
    <>
      <div className="flex flex-col gap-1.5">
        <label htmlFor={id} className="text-sm font-medium">
          Exit node
        </label>
        <SearchSelect
          id={id}
          options={options}
          value={form.exitNode}
          placeholder="Choose a device"
          onChange={(exitNode) => {
            const node = nodes?.find((n) => n.address === exitNode);
            set({ exitNode, exitName: node?.name ?? '' });
          }}
        />
        {errors['exitNode'] !== undefined && (
          <p role="alert" className="text-xs font-medium text-destructive">
            {errors['exitNode']}
          </p>
        )}
        {nodes?.length === 0 && (
          <p className="text-xs text-muted-foreground">
            No device offers to be one yet. In its Tailscale app, choose “Run as exit node”, then approve it.
          </p>
        )}
      </div>
      <NetworkPicks
        label="Whose internet goes through it"
        networks={data.networks}
        value={form.exitNets}
        error={errors['exitNets']}
        onChange={(exitNets) => {
          set({ exitNets });
        }}
      />
      <Toggle
        label="Kill switch"
        text="While Tailscale isn’t connected, those networks have no internet, rather than going out by your own connection. While only the exit node is away, nothing gets out either way."
        option={uciOption('killSwitch')}
        checked={form.killSwitch}
        onChange={(killSwitch) => {
          set({ killSwitch });
        }}
      />
      <Toggle
        label="The router’s own traffic too"
        text="The router’s own traffic, DNS lookups among it, goes through the exit node. Off, websites’ names are still looked up over your own connection."
        option={uciOption('exitRouter')}
        checked={form.exitRouter}
        onChange={(exitRouter) => {
          set({ exitRouter });
        }}
      />
    </>
  );
}
