import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
// Diagnostics: the switches that change how the router runs while chasing a
// dropout or a crash (the debug log's counters and snapshot, the kernel's
// memory error checker, KFENCE). They live in milkflint.logs with the Logs
// page's settings and are written the same way (../logs/api.ts); what they
// record shows on the Logs page's Debug and Crashes tabs.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { Card, CardContent } from '@/components/ui/card';
import { Switch } from '@/components/ui/switch';
import type { LogSettings } from '../logs/api';
import { explain } from '@/components/explain';

type Diagnostic = 'counters' | 'snapshot' | 'kfence';

const rows: { key: Diagnostic; option: string; label: string; text: string }[] = [
  {
    key: 'counters',
    option: 'debug_counters',
    get label(): string {
      return tx('tuning', 'diagnostics.counters.label');
    },
    get text(): string {
      return tx('tuning', 'diagnostics.counters.text');
    },
  },
  {
    key: 'snapshot',
    option: 'debug_snapshot',
    get label(): string {
      return tx('tuning', 'diagnostics.snapshot.label');
    },
    get text(): string {
      return tx('tuning', 'diagnostics.snapshot.text');
    },
  },
  {
    key: 'kfence',
    option: 'kfence',
    get label(): string {
      return tx('tuning', 'diagnostics.kfence.label');
    },
    get text(): string {
      return tx('tuning', 'diagnostics.kfence.text');
    },
  },
];

export function DiagnosticsCard({
  form,
  set,
}: {
  form: LogSettings;
  set: (key: Diagnostic, value: boolean) => void;
}): ReactElement {
  const on = rows.filter((r) => form[r.key]).length;
  return (
    <Card id="diagnostics" className="scroll-mt-6">
      <CardHeading
        title={tx('tuning', 'now.diagnostics')}
        description={tx('tuning', 'diagnostics.description')}
        status={
          on > 0 && (
            <>
              {tx('tuning', 'diagnostics.whatTheyRecordIsOnThe')}{' '}
              <Link {...pageLink('logs')} className="font-medium link">
                {tx('tuning', 'diagnostics.logs')}
              </Link>
              {carryOn(tx('tuning', 'diagnostics.page'))}
            </>
          )
        }
      />
      <CardContent className="grid divide-y lg:grid-cols-3 lg:gap-x-8 lg:divide-y-0">
        {rows.map((r) => (
          <Field key={r.key} id={`diag-${r.key}`} label={r.label} {...explain(r.text, [`milkflint.logs.${r.option}`])}>
            <Switch
              id={`diag-${r.key}`}
              checked={form[r.key]}
              onCheckedChange={(v) => {
                set(r.key, v);
              }}
            />
          </Field>
        ))}
      </CardContent>
    </Card>
  );
}
