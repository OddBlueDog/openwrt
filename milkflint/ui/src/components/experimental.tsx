import { tx } from '@/i18n/core';
// The small "Experimental" label beside a setting's control, as the
// Operating Mode page's faster bridging has it; and "Alpha", the same label
// beside the title of a page whose whole feature is experimental.
import type { ReactElement } from 'react';
import { Badge } from '@/components/ui/badge';

export function ExperimentalBadge(): ReactElement {
  return (
    <Badge variant="outline" className="shrink-0 font-normal">
      {tx('components', 'experimental.experimental')}
    </Badge>
  );
}

export function AlphaBadge(): ReactElement {
  return (
    <Badge variant="outline" className="shrink-0 font-normal">
      {tx('components', 'experimental.alpha')}
    </Badge>
  );
}
