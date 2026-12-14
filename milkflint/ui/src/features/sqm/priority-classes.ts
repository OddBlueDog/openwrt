// CAKE exports tins low to high. These indices do not depend on the
// sort order in the rule editor, or on an access point's QoS map.
export const classNames = ['Background', 'Normal', 'Video', 'Voice & games'] as const;
export const classOrder = [3, 2, 1, 0] as const;
export type ClassIndex = (typeof classOrder)[number];
export const directions = ['Download', 'Upload'] as const;
export type Side = (typeof directions)[number];
export const colors = ['var(--chart-4)', 'var(--chart-3)', 'var(--chart-2)', 'var(--chart-1)'] as const;
