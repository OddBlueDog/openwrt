// A card's buttons that open their choices in place: the choices take the
// focus and Escape closes them, as a menu would, and the focus goes back to
// the button that opened them, so the keyboard and a screen reader never
// lose their place.
import { type RefObject, useEffect, useEffectEvent, useRef } from 'react';

/**
 * For the element around the buttons and their choices (a role="group"), with
 * which one is open. Each button says what it opens in `data-opens`.
 */
export function useChoices(open: string | undefined, close: () => void): RefObject<HTMLDivElement | null> {
  const around = useRef<HTMLDivElement>(null);
  const before = useRef(open);
  const onClose = useEffectEvent(close);
  useEffect(() => {
    const el = around.current;
    const opened = before.current;
    before.current = open;
    if (el === null) return;
    if (open === undefined) {
      // only a focus that went with the choices: not one that has moved on
      if (opened !== undefined && document.activeElement === document.body)
        (el.querySelector<HTMLElement>(`[data-opens="${opened}"]`) ?? el.querySelector('button'))?.focus();
      return;
    }
    el.querySelector<HTMLElement>('[role="group"] :is(button, input):not(:disabled)')?.focus();
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return;
      e.stopPropagation();
      onClose();
    };
    el.addEventListener('keydown', onKey);
    return () => {
      el.removeEventListener('keydown', onKey);
    };
  }, [open]);
  return around;
}
