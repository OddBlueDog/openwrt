import type { ReactElement } from 'react';
import { tx } from '@/i18n';
import { type Awg, awgLines } from '@/lib/api/amneziawg';

/** The same public parameters a device gets in its profile. Never show keys here. */
export function AwgParameters({ value }: { value: Awg }): ReactElement {
  return (
    <details className="text-sm">
      <summary className="cursor-pointer font-medium text-foreground">{tx('vpn', 'awg.parameters')}</summary>
      <pre className="mt-2 rounded-md border bg-muted p-3 font-mono text-xs leading-relaxed wrap-anywhere whitespace-pre-wrap select-all">
        {awgLines(value).join('\n')}
      </pre>
    </details>
  );
}
