// Where the logo is, as seen from the panel: MilkGlance is poured out of it and
// drains back into it (style.css has the motion, this only measures).

/** Once it's under way this long, the logo that flies along has missed it. */
const LATE_MS = 150;
/** As far below the logo the panel's arrow still points at it. */
const NEAR_PX = 24;

/** Call it when the panel is there, again when its content is, and just before it closes. */
export function aim(panel: HTMLElement, logo: Element, since = 0): void {
  const from = logo.getBoundingClientRect();
  // the menu it was opened from has gone
  if (from.width === 0) return;
  const to = panel.getBoundingClientRect();
  const put = (name: string, px: number): void => {
    panel.style.setProperty(name, `${String(px)}px`);
  };
  put('--pour-top', from.top - to.top);
  put('--pour-left', from.left - to.left);
  put('--pour-right', to.right - from.right);
  put('--pour-bottom', to.bottom - from.bottom);
  const gap = to.top - from.bottom;
  panel.toggleAttribute('data-points', gap > 0 && gap < NEAR_PX);
  put('--arrow-at', from.left + from.width / 2 - to.left);
  const mark = panel.querySelector('.mf-glance-mark')?.getBoundingClientRect();
  const flies = mark !== undefined && mark.width > 0 && since < LATE_MS;
  panel.toggleAttribute('data-flies', flies);
  if (!flies) return;
  put('--mark-top', mark.top - to.top);
  put('--mark-left', mark.left - to.left);
  put('--mark-size', mark.width);
  put('--fly-x', from.left - mark.left);
  put('--fly-y', from.top - mark.top);
  panel.style.setProperty('--fly-scale', String(from.width / mark.width));
}

/** The logo takes the last of it back. */
export function swallow(logo: Element): void {
  if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  logo.animate([{ scale: 1 }, { scale: 1.16, offset: 0.35 }, { scale: 1 }], { duration: 320, delay: 200, easing: 'ease-out' });
}
