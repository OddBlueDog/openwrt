// A tab left open over a firmware update (src/lib/update.ts): reload when the
// router names another entry bundle than the one running, once per bundle.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { updateStep } from '../src/lib/update.ts';

const RUNNING = 'http://192.168.1.1/milkflint/assets/index-AAAAAAAA.js';

test('the router names the bundle that is running, or gave no answer: nothing to do', () => {
  assert.equal(updateStep(RUNNING, '/milkflint/assets/index-AAAAAAAA.js', null), 'current');
  assert.equal(
    updateStep('https://router.lan/milkflint/assets/index-AAAAAAAA.js', '/milkflint/assets/index-AAAAAAAA.js', null),
    'current',
  );
  assert.equal(updateStep(RUNNING, undefined, null), 'current');
});

test('the router names another bundle: reload, whatever an earlier update reloaded for', () => {
  assert.equal(updateStep(RUNNING, '/milkflint/assets/index-BBBBBBBB.js', null), 'reload');
  assert.equal(updateStep(RUNNING, '/milkflint/assets/index-BBBBBBBB.js', '/milkflint/assets/index-AAAAAAAA.js'), 'reload');
});

test('already reloaded for that bundle and still not running it: no second reload', () => {
  assert.equal(updateStep(RUNNING, '/milkflint/assets/index-BBBBBBBB.js', '/milkflint/assets/index-BBBBBBBB.js'), 'stuck');
});
