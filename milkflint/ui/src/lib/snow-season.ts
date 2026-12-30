// When the menu's logo has a snowman in it: 21 to 26 December, both
// days included, on the router's calendar.

/**
 * True on the season's days. `localMs` is the router's wall clock as if it
 * were UTC (system info's localtime, in ms), so it's read back as UTC and
 * this device's own time zone never comes into it.
 */
export function inSnowSeason(localMs: number): boolean {
  const day = new Date(localMs);
  return day.getUTCMonth() === 11 && day.getUTCDate() >= 21 && day.getUTCDate() <= 26;
}
