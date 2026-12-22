import { createContext } from 'react';

// Editors, the lookup and the check sheet use the same selected APs.
export const MapContext = createContext<{
  maps: string[] | undefined;
  ethernet: boolean;
  /** Smart Queue is on, so there are queues to sort by these marks */
  shaping: boolean;
}>({ maps: undefined, ethernet: false, shaping: true });
