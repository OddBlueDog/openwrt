// When the menu's logo has a snowman in it: 1 December to 1 January, both
// days included, on the router's calendar.

/**
 * True on the season's days. `localMs` is the router's wall clock as if it
 * were UTC (system info's localtime, in ms), so it's read back as UTC and
 * this device's own time zone never comes into it.
 */
export function inSnowSeason(localMs: number): boolean {
  const day = new Date(localMs);
  return day.getUTCMonth() === 11 || (day.getUTCMonth() === 0 && day.getUTCDate() === 1);
}
