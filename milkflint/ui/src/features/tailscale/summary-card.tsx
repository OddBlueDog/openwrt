import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
// What a save sets up, before and after it: in words, then the sections by
// name for whoever wants to find them in LuCI.
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { MoreSettings } from '@/components/more-settings';
import { Card, CardContent } from '@/components/ui/card';
import { pageLink } from '@/lib/router';
import { CheckItem } from '../remote-access/parts';
import type { TailscaleData } from './build';
import type { TailscaleForm } from './model';
import { describe, written } from './summary';

export function SummaryCard({ form, data, dirty }: { form: TailscaleForm; data: TailscaleData; dirty: boolean }): ReactElement {
  const kinds = written(form, data);
  const count = kinds.reduce((n, k) => n + k.names.length, 0);
  return (
    <Card>
      <CardHeading
        title={tx('tailscale', 'summaryCard.whatThisSetsUp')}
        status={dirty ? tx('tailscale', 'summaryCard.onceSaved') : tx('tailscale', 'summaryCard.asSaved')}
      />
      <CardContent className="flex flex-col gap-4">
        <ul className="grid gap-x-8 gap-y-2 lg:grid-cols-2">
          {describe(form, data).map((l) => (
            <CheckItem key={l.text} yes={l.ok}>
              {l.text}
            </CheckItem>
          ))}
        </ul>
        {count > 0 && (
          <MoreSettings
            title={tx('tailscale', 'summaryCard.theSectionsItWrites')}
            layout="stacked"
            summary={tx('tailscale', 'summaryCard.inOpenWrtsOwnConfig', { count: String(count) })}
          >
            <dl className="flex flex-col gap-3 text-sm">
              {kinds.map((k) => (
                <div key={k.title} className="flex flex-col gap-0.5">
                  <dt className="font-medium">{k.title}</dt>
                  <dd className="font-mono text-xs [overflow-wrap:anywhere] text-muted-foreground">{k.names.join(', ')}</dd>
                </div>
              ))}
            </dl>
          </MoreSettings>
        )}
        <p className="border-t pt-3 text-xs text-muted-foreground">
          {tx('tailscale', 'summaryCard.eachComesAndGoesWithItsBlock')}{' '}
          <Link {...pageLink('firewall', 'zones')} className="font-medium link underline-offset-4">
            {tx('tailscale', 'summaryCard.firewallPage')}
          </Link>
          {carryOn(tx('tailscale', 'summaryCard.andShownInLuCIUnderNetworkFirewall'))}
        </p>
      </CardContent>
    </Card>
  );
}
