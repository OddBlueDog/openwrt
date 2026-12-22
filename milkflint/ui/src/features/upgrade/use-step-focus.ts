import { type RefObject, useEffect, useRef } from 'react';

/**
 * For the step's heading: when a new step, or a card that was there before
 * the step and has gone (`card`), takes the pressed button away and leaves
 * the keyboard nowhere, it goes on from the step's title.
 */
export function useStepFocus(title: string, card: boolean, heading: RefObject<HTMLElement | null>): void {
  const was = useRef({ title, card });
  useEffect(() => {
    const before = was.current;
    was.current = { title, card };
    // the first one drawn isn't a step taken: opening the page moves nothing
    if (before.title === '' || (before.title === title && !(before.card && !card))) return;
    const at = document.activeElement;
    if (at === null || at === document.body) heading.current?.focus({ preventScroll: true });
  }, [title, card, heading]);
}
