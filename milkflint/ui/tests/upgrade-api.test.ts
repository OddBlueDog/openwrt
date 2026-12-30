import assert from 'node:assert/strict';
import { test } from 'node:test';
import { uploadImage } from '../src/features/upgrade/api.ts';

test('leaving Firmware upgrade before the upload starts sends no file', async () => {
  // An already aborted signal won't fire another event. Reject before
  // even constructing the browser's XMLHttpRequest.
  const file = new File(['x'], 'milkflint-sysupgrade.bin');
  await assert.rejects(
    uploadImage(file, () => assert.fail('upload started'), AbortSignal.abort()),
    { name: 'AbortError' },
  );
});
