// The flags ./flags.tsx draws, by id: a country's ISO 3166 code in lower
// case, or a name for a nation within one (Wales, Scotland).
export const flagIds = ['gb', 'es', 'tr', 'fr', 'de', 'cn', 'tw', 'jp', 'it', 'kr', 'ru', 'br', 'wales', 'scotland'] as const;

export type FlagId = (typeof flagIds)[number];
