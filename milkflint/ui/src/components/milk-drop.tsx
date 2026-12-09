// Filtered Milk's mark beside its page's title: a drop of milk, white and
// shiny, slowly changing shape (styles.css's .milk-drop). Only decoration:
// screen readers skip it, and it takes the size of the text it sits in.
import type { ReactElement } from 'react';

export function MilkDrop(): ReactElement {
  return <span aria-hidden="true" data-slot="milk-drop" className="milk-drop ml-[0.3em]" />;
}
