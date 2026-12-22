// Moving the keyboard's focus to something a render is about to draw.

export function focusAfterRender(target: () => HTMLElement | null): void {
  requestAnimationFrame(() => {
    const element = target();
    if (!element || element.closest('[hidden]')) return;
    element.focus({ preventScroll: true });
    element.scrollIntoView({ block: 'center' });
  });
}

/** Runs `then` once `find` has its element, or after about three seconds without it. */
export function whenPresent(find: () => HTMLElement | null, then: () => void, frames = 180): void {
  if (find() !== null || frames <= 0) then();
  else
    requestAnimationFrame(() => {
      whenPresent(find, then, frames - 1);
    });
}
