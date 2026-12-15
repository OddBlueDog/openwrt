// Keep keyboard focus clear of the phone header and setup bar (WCAG 2.2,
// 2.4.11 Focus Not Obscured). styles.css adds their heights to the page's
// scroll padding. A bar hidden at this width counts as 0.
import { type RefObject, useEffect } from 'react';

export function useStickyOffset(bar: RefObject<HTMLElement | null>, edge: 'top' | 'bottom'): void {
  useEffect(() => {
    const root = document.documentElement;
    const property = `--mf-sticky-${edge}`;
    const update = (): void => {
      const el = bar.current;
      const height = el !== null && el.getClientRects().length > 0 ? el.getBoundingClientRect().height : 0;
      root.style.setProperty(property, `${String(height)}px`);
    };
    const observer = new ResizeObserver(update);
    if (bar.current !== null) observer.observe(bar.current);
    window.addEventListener('resize', update);
    update();
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', update);
      root.style.removeProperty(property);
    };
  }, [bar, edge]);
}
