import { createContext } from 'react';

// Editors, the lookup and the check sheet use the same selected APs.
export const MapContext = createContext<{ maps: string[] | undefined; ethernet: boolean }>({ maps: undefined, ethernet: false });
