// Words joined for a sentence, as every page lists names, ports and networks.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { listText } from '@/lib/format';

test('a list in a sentence: nothing, one, two with "and", more with commas before it', () => {
  assert.equal(listText([]), '');
  assert.equal(listText(['LAN 1']), 'LAN 1');
  assert.equal(listText(['LAN 1', 'LAN 2']), 'LAN 1 and LAN 2');
  assert.equal(listText(['Cameras', 'IoT', 'Guests']), 'Cameras, IoT and Guests');
});
