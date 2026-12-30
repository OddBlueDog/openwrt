import type { ReactElement } from 'react';
import { useMacVendor } from '@/lib/mac-vendor';

/** The MAC stays selectable by itself, with the registered owner underneath. */
export function MacAddress({ mac }: { mac: string }): ReactElement {
  const vendor = useMacVendor(mac);
  return (
    <span className="flex min-w-0 flex-col text-xs">
      <span className="font-mono">{mac}</span>
      {vendor !== undefined && <span className="max-w-60 text-pretty wrap-anywhere text-muted-foreground">{vendor}</span>}
    </span>
  );
}
