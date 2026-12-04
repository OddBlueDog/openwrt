// Copying text to the clipboard from a page the router may serve over plain
// HTTP, where the Clipboard API isn't there.

/** Copies `text` via the Clipboard API on HTTPS/localhost, or a hidden textarea fallback on plain HTTP. */
export function copyText(text: string, host: HTMLElement = document.body): boolean {
  if (window.isSecureContext && 'clipboard' in navigator) {
    void navigator.clipboard.writeText(text).catch(() => undefined);
    return true;
  }
  const active = document.activeElement;
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.readOnly = true;
  textarea.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
  host.append(textarea);
  textarea.focus({ preventScroll: true });
  textarea.setSelectionRange(0, text.length);
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- the one way to copy on a plain-http page
  const ok = document.execCommand('copy');
  textarea.remove();
  if (active instanceof HTMLElement) active.focus({ preventScroll: true });
  return ok;
}
