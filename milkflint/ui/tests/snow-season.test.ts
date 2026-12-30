// The days the menu's logo has its snowman: 21 to 26 December, on the
// router's calendar, whatever time zone this device is in.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { inSnowSeason } from '../src/lib/snow-season.ts';

/** The router's wall clock, as system info's localtime gives it: read as if it were UTC. */
const wall = (text: string): number => Date.parse(`${text}Z`);

const own = process.env['TZ'];
afterEach(() => {
  if (own === undefined) delete process.env['TZ'];
  else process.env['TZ'] = own;
});

const EDGES = [
  ['2026-12-01T00:00:00', false],
  ['2026-12-20T23:59:59.999', false],
  ['2026-12-21T00:00:00', true],
  ['2026-12-25T12:00:00', true],
  ['2026-12-26T23:59:59.999', true],
  ['2026-12-27T00:00:00', false],
  ['2027-01-01T00:00:00', false],
  ['2027-06-25T12:00:00', false],
  ['2027-12-21T00:00:00', true],
] as const;

test('from the start of 21 December through the end of 26 December', () => {
  for (const [at, snow] of EDGES) assert.equal(inSnowSeason(wall(at)), snow, at);
});

test('the router’s day counts, not this device’s: the same edges from 14 hours ahead and 11 behind', () => {
  for (const zone of ['Pacific/Kiritimati', 'Pacific/Pago_Pago']) {
    process.env['TZ'] = zone;
    // the zone took: the device's own hour isn't the router's
    assert.notEqual(new Date(wall('2026-12-21T00:00:00')).getHours(), 0, zone);
    for (const [at, snow] of EDGES) assert.equal(inSnowSeason(wall(at)), snow, `${zone} ${at}`);
  }
});
