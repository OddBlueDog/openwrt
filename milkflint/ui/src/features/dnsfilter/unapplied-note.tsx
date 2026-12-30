// The router gives only so many people and networks settings of their own.
// The pages refuse the next one; for settings written by hand, this says
// whose aren't applied, so nobody thinks a filter is on that isn't.
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { tx } from '@/i18n/core';
import { listText } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import { dnsFilterQueries } from './queries';

export function UnappliedNote({ name }: { name: (id: string) => string }): ReactElement | null {
  const { data } = useLive(dnsFilterQueries.statusEvery15s());
  const unapplied = data?.unapplied ?? [];
  if (unapplied.length === 0) return null;
  return (
    <Alert variant="warning">
      <TriangleAlertIcon />
      <AlertTitle>{tx('dnsfilter', 'unapplied.title')}</AlertTitle>
      <AlertDescription>{tx('dnsfilter', 'unapplied.body', { who: listText(unapplied.map(name)) })}</AlertDescription>
    </Alert>
  );
}
