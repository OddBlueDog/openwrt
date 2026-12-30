// The section a firewall sheet was opened on, through the reads that land
// while it's open (see Opened in model.ts).
import { useState } from 'react';
import { tx } from '@/i18n/core';
import type { Section } from '@/lib/api/uci';

export interface OpenedSection {
  /** as it is now: what a save writes to */
  section: Section | undefined;
  /** as last read, so the sheet goes on showing it once it has gone */
  last: Section | undefined;
  /** what to tell the user once it has gone: nothing can be saved */
  gone: string | undefined;
}

/** `name`: the section's; undefined for a sheet that adds one. */
export function useOpenedSection(name: string | undefined, sections: readonly Section[]): OpenedSection {
  const section = name === undefined ? undefined : sections.find((s) => s['.name'] === name);
  const [last, setLast] = useState(section);
  if (section !== undefined && section !== last) setLast(section);
  return {
    section,
    last: section ?? last,
    gone: name !== undefined && section === undefined ? tx('firewall', 'sheet.gone') : undefined,
  };
}
