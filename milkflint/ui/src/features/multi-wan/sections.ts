// Shared with the routing patch in source/feed/overrides/mwan3.
export const wanName = (port: string): string => 'mfwan_' + port;
export const isWanPort = (name: string): boolean => /^mfwan_lan\d+$/.test(name);
export const wanTable = (id: number, links: number): boolean => id > 30000 && id <= 30000 + links;
