import { tx } from '@/i18n/core';
import { call, getSessionId } from '@/lib/ubus';
import { type OwnFile, type OwnFiles, type Problem, RefusedError, type Releases, type Status } from './model';

const IMAGE_PATH = '/tmp/firmware.bin';

/** Upload the image to the router's RAM through cgi-io (as LuCI does), reporting progress 0..1. */
export function uploadImage(file: File, onProgress: (fraction: number) => void, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    signal?.throwIfAborted();
    const form = new FormData();
    form.append('sessionid', getSessionId());
    form.append('filename', IMAGE_PATH);
    form.append('filemode', '0600');
    form.append('filedata', file);
    const xhr = new XMLHttpRequest();
    xhr.open('POST', '/cgi-bin/cgi-upload');
    xhr.upload.onprogress = (e) => {
      if (e.lengthComputable) onProgress(e.loaded / e.total);
    };
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) resolve();
      else reject(new Error(tx('upgrade', 'api.theUploadFailedTryAgain', { status: String(xhr.status) })));
    };
    xhr.onerror = () => {
      reject(new Error(tx('upgrade', 'api.theUploadFailedTheRouterStoppedResponding')));
    };
    xhr.onabort = () => {
      reject(new DOMException(tx('upgrade', 'api.stopped'), 'AbortError'));
    };
    signal?.addEventListener('abort', () => {
      xhr.abort();
    });
    xhr.send(form);
  });
}

/** Where the upgrade stands: the router keeps it, so a reload changes nothing. */
export function getStatus(): Promise<Status> {
  return call('milkflint.upgrade', 'status', {});
}

/** What the image's own packages change, by name. */
export async function getChanges(): Promise<{ name: string; now: string | null; next: string | null }[]> {
  return (await call('milkflint.upgrade', 'changes', {})).packages;
}

/** The user's own files that an upgrade leaves behind unless they're picked. */
export function getOwnFiles(): Promise<OwnFiles> {
  return call('milkflint.upgrade', 'files', {});
}

async function started(reply: Promise<{ started: boolean; error: Problem['code'] | null }>): Promise<void> {
  const { started: yes, error } = await reply;
  if (!yes) throw new RefusedError(error ?? 'busy');
}

/** Have the router look at the image it has. `name`: the uploaded file's; without one, it looks at it again. */
export function checkImage(name?: string): Promise<void> {
  return started(call('milkflint.upgrade', 'check', name === undefined ? {} : { name }));
}

/** Ask GitHub (from the router) for MilkFlint's newest release. Only ever because the user pressed the button. */
export function getReleases(): Promise<Releases> {
  return call('milkflint.upgrade', 'releases', {});
}

export function fetchRelease(version: string): Promise<void> {
  return started(call('milkflint.upgrade', 'fetch', { version }));
}

export function downloadPackages(names: string[]): Promise<void> {
  return started(call('milkflint.upgrade', 'download', { names }));
}

/** Stop what's under way: a release or an image being looked at goes, a download of packages only stops. */
export async function cancelDownload(): Promise<void> {
  await call('milkflint.upgrade', 'cancel', {});
}

export interface Install {
  /** false: erase the settings */
  keep: boolean;
  /** install although the checks failed */
  force: boolean;
  /** bring the downloaded packages along */
  packages: boolean;
  /** the user's own files to keep, as they were listed: anything else by now is refused */
  files: Pick<OwnFile, 'path' | 'kind' | 'target'>[];
  /** the image and the packages this is about (another tab may have brought others) */
  image: string;
  names: string[];
}

export function startUpgrade(install: Install): Promise<void> {
  return started(call('milkflint.upgrade', 'start', install));
}

export async function discardImage(): Promise<void> {
  await call('milkflint.upgrade', 'discard', {});
}

/** How the last upgrade went has been seen. */
export async function dismissLast(): Promise<void> {
  const { done } = await call('milkflint.upgrade', 'dismiss', {});
  if (!done) throw new Error(tx('upgrade', 'api.theRouterCouldntNoteThatCheckIts'));
}
