import { tx } from '@/i18n/core';
// Discovery in a subnet's editor: the switch that pairs it with the main
// network, which services cross, and whether what's found can be reached.
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Switch } from '@/components/ui/switch';
import { linkName, SERVICE_FILTERS, serviceFilterLabel } from './discovery';
import type { VnetForm } from './vnet';

/** Two service types, as typed: the router’s own words, not the reader’s. */
const SERVICE_EXAMPLE = '_ipp._tcp _airplay._tcp';

export function DiscoveryFields({
  f,
  label,
  blocked,
  paused,
  error,
  onChange,
}: {
  f: VnetForm;
  /** what the subnet is called */
  label: string;
  /** the main network isn't let through to it */
  blocked: boolean;
  /** it's paired, and discovery is off for every pair */
  paused: boolean;
  error: string | undefined;
  onChange: (patch: Partial<VnetForm>) => void;
}): ReactElement {
  const id = f.id;
  const found = paused ? tx('vlans', 'discovery.pausedOnTheSubnetsTab') : tx('vlans', 'discovery.mainNetworkCanFind');
  return (
    <>
      <Field
        id={`${id}-mdns`}
        trailing
        label={tx('vlans', 'discovery.letTheMainNetworkFind')}
        status={f.mdns && !blocked ? found : undefined}
        {...explain(tx('vlans', 'discovery.whatItDoes'), [`milkflint.${linkName(id)}`, `firewall.${id}_mdns`])}
      >
        <Switch
          id={`${id}-mdns`}
          checked={f.mdns}
          onCheckedChange={(mdns) => {
            onChange({ mdns });
          }}
        />
      </Field>
      {f.mdns && (
        <>
          {blocked && (
            <div className="py-3.5">
              <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('vlans', 'discovery.foundButNotReachable')}>
                <p>{tx('vlans', 'discovery.allowItAbove', { subnet: label })}</p>
              </Note>
            </div>
          )}
          <Field
            id={`${id}-services`}
            label={tx('vlans', 'discovery.whatCanBeFound')}
            {...explain(tx('vlans', 'discovery.whichServices'), [`milkflint.${linkName(id)}.services`])}
          >
            <Segmented
              id={`${id}-services`}
              label={tx('vlans', 'discovery.whatCanBeFound')}
              value={f.mdnsServices}
              options={SERVICE_FILTERS.map((value) => ({ value, label: serviceFilterLabel(value) }))}
              onChange={(mdnsServices) => {
                onChange({ mdnsServices });
              }}
            />
          </Field>
          {f.mdnsServices === 'custom' && (
            <Field
              id={`${id}-custom`}
              label={tx('vlans', 'discovery.serviceTypes')}
              error={error}
              {...explain(tx('vlans', 'discovery.serviceTypesHint'), [`milkflint.${linkName(id)}.service`])}
            >
              <Input
                id={`${id}-custom`}
                className="font-mono"
                placeholder={SERVICE_EXAMPLE}
                value={f.mdnsCustom}
                aria-invalid={error !== undefined}
                onChange={(e) => {
                  onChange({ mdnsCustom: e.target.value });
                }}
              />
            </Field>
          )}
        </>
      )}
    </>
  );
}
