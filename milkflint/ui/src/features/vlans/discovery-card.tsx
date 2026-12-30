import { tx } from '@/i18n/core';
// The Subnets tab's card for discovery between subnets: the pairs, what
// crosses each, and the switch for all of them. A pair is made in its
// subnet's editor.
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Switch } from '@/components/ui/switch';
import type { ExtraId } from '../networks';
import type { PairRow } from './discovery';

export function DiscoveryCard({
  on,
  pairs,
  onSwitch,
  onEdit,
}: {
  on: boolean;
  pairs: readonly PairRow[];
  onSwitch: (on: boolean) => void;
  onEdit: (id: ExtraId) => void;
}): ReactElement {
  const title = tx('vlans', 'discovery.discoveryBetweenSubnets');
  return (
    <Card role="region" aria-label={title}>
      <CardHeading
        title={title}
        description={tx('vlans', 'discovery.description')}
        status={
          pairs.length === 0 ? tx('vlans', 'discovery.noPairsYet') : on ? undefined : tx('vlans', 'discovery.offForEveryPair')
        }
        action={pairs.length === 0 ? undefined : <Switch aria-label={title} checked={on} onCheckedChange={onSwitch} />}
      />
      <CardContent className="flex flex-col gap-3 text-sm">
        {pairs.length > 0 && (
          <ul className="divide-y border-t">
            {pairs.map((p) => (
              <li key={p.section} className="flex items-start justify-between gap-3 py-2.5">
                <div className="min-w-0">
                  <p className="font-medium">{p.title}</p>
                  <p className="text-muted-foreground">{p.services}</p>
                  {on && p.blocked && (
                    <p className="mt-1 flex items-start gap-1.5 text-warning">
                      <TriangleAlertIcon className="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                      {tx('vlans', 'discovery.mainCantReach', { subnet: p.subnet })}
                    </p>
                  )}
                </div>
                {p.edit !== undefined && (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="text-primary hover:text-primary"
                    aria-label={tx('vlans', 'discovery.editPair', { title: p.title })}
                    onClick={() => {
                      if (p.edit !== undefined) onEdit(p.edit);
                    }}
                  >
                    {tx('vlans', 'subnetsTab.edit')}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
        <p className="max-w-prose text-muted-foreground">{tx('vlans', 'discovery.ssdpIsntCovered')}</p>
      </CardContent>
    </Card>
  );
}
