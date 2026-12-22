// Getting an image here: chosen or dropped, sent up, downloaded by the
// router, looked at.
import { type ReactElement, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { formatBytes } from '@/lib/format';
import { errorMessage } from '@/lib/utils';
import { Choose } from './choose';
import { type Image, problemText, RefusedError, type Status, type Words } from './model';
import { type Screen, StepFoot } from './parts';
import { useCancel, useReleases, useSendImage } from './queries';
import type { Coming } from './strip';
import { Checking, FetchingRelease, Uploading } from './transfer';
import { useFileDrop } from './use-file-drop';

/** Anything bigger isn't a firmware image (the Flint 2's are 16–45 MB), and the upload goes to RAM. */
const MAX_IMAGE_BYTES = 128 * 1024 * 1024;

/** Why a file isn't here: the router wouldn't look at it, or it never arrived. */
const refusal = (error: Error): Words =>
  error instanceof RefusedError
    ? problemText(error.code)
    : { title: 'The file didn’t get to the router', text: errorMessage(error) };

export function useImageArrival(status: Status | undefined): {
  screen: Screen | undefined;
  image: Image | null | undefined;
  /** an image that isn't known yet */
  coming: Coming | undefined;
} {
  const send = useSendImage();
  const cancel = useCancel();
  // here and not in the step, so a download that was stopped finds the release again
  const look = useReleases();
  const [sending, setSending] = useState<{ name: string; progress: number; stop: () => void }>();
  const [refused, setRefused] = useState<Words>();
  const upload = useRef<AbortController>(null);
  const { mutate } = send;
  const stage = status?.stage;
  // the router takes no image meanwhile
  const busy = status?.installing === true || status?.retry.busy === true;
  const waiting = stage === 'empty' && sending === undefined && !busy;

  // leaving the page stops an upload: the file is this page's to send
  useEffect(
    () => () => {
      upload.current?.abort();
    },
    [],
  );
  const take = useCallback(
    (file: File) => {
      if (file.size > MAX_IMAGE_BYTES) {
        setRefused({
          title: 'That isn’t a firmware image',
          text: `${file.name} is ${formatBytes(file.size)}, too big to be one.`,
        });
        return;
      }
      setRefused(undefined);
      const abort = new AbortController();
      upload.current = abort;
      const stop = (): void => {
        abort.abort();
      };
      setSending({ name: file.name, progress: 0, stop });
      mutate(
        {
          file,
          signal: abort.signal,
          onProgress: (progress) => {
            setSending({ name: file.name, progress, stop });
          },
        },
        {
          onError: (error) => {
            if (!abort.signal.aborted) setRefused(refusal(error));
          },
          onSettled: () => {
            setSending(undefined);
          },
        },
      );
    },
    [mutate],
  );
  const dragging = useFileDrop(waiting, take);

  const stopButton = (onStop: () => void, busy = false): ReactElement => (
    <Button variant="outline" disabled={busy} onClick={onStop}>
      Stop
    </Button>
  );
  const screen = ((): Screen | undefined => {
    if (sending !== undefined) {
      return {
        at: 0,
        title: 'Sending the file to the router',
        body: <Uploading name={sending.name} progress={sending.progress} />,
        foot: (
          <StepFoot careful safety="Keep this page open until the file has arrived. Nothing is installed yet.">
            {stopButton(sending.stop)}
          </StepFoot>
        ),
      };
    }
    switch (status?.stage) {
      case 'empty':
        return {
          at: 0,
          title: 'Choose the firmware',
          body: <Choose dragging={dragging} busy={busy} problem={status.problem} refused={refused} look={look} onFile={take} />,
          foot: (
            <StepFoot safety="Choosing changes nothing: the router checks the file first, and you confirm before it’s installed." />
          ),
        };
      case 'fetching':
        return {
          at: 0,
          title: 'Downloading the release',
          about: 'Straight to the router, from GitHub. Its signature and SHA-256 are checked.',
          body: <FetchingRelease transfer={status.transfer} />,
          foot: (
            <StepFoot safety="The router carries on if you leave this page. Nothing is installed yet.">
              {stopButton(() => {
                cancel.mutate();
              }, cancel.isPending)}
            </StepFoot>
          ),
        };
      case 'checking':
        return {
          at: 0,
          title: 'Checking the image',
          about: 'The router opens it to read, without installing anything.',
          body: <Checking looked={status.image !== null} />,
          foot: (
            <StepFoot safety="Usually a few seconds. You can leave this page. Stopping takes the image off the router again.">
              {stopButton(() => {
                cancel.mutate();
              }, cancel.isPending)}
            </StepFoot>
          ),
        };
      case 'ready':
      case 'downloading':
      case 'downloaded':
      case 'starting':
      case undefined:
        return undefined;
    }
  })();
  const coming = ((): Coming | undefined => {
    if (sending !== undefined) return { how: 'On its way', what: sending.name };
    if (stage === 'fetching') {
      const version = status?.transfer?.version;
      return { how: 'On its way', what: version === null || version === undefined ? 'From GitHub.' : `MilkFlint ${version}` };
    }
    return stage === 'checking' ? { how: 'Being checked', what: 'The router is looking into it.' } : undefined;
  })();
  return { screen, image: sending === undefined ? status?.image : undefined, coming };
}
