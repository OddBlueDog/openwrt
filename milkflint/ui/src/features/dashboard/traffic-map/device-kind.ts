// What kind of device a name says it is, for its icon on the traffic map.
// The router doesn't know, so only a name that says so counts ("Sam's
// iPhone", "PlayStation-5"); any other device gets the neutral icon.
export type DeviceKind =
  | 'phone'
  | 'tablet'
  | 'laptop'
  | 'computer'
  | 'tv'
  | 'console'
  | 'speaker'
  | 'printer'
  | 'camera'
  | 'doorbell'
  | 'watch'
  | 'light'
  | 'plug'
  | 'storage';

// the first that matches, so the narrower words come first ("Apple TV" before "Apple", "Galaxy Tab" before "Galaxy")
const KINDS: readonly (readonly [DeviceKind, RegExp])[] = [
  ['watch', /\bwatch/],
  ['doorbell', /doorbell/],
  ['camera', /\b(?:cam|camera|webcam|cctv|reolink|arlo|wyze ?cam)\b/],
  ['tv', /\b(?:tv|appletv|bravia|roku|chromecast|fire ?stick|shield|webos|firetv)\b/],
  ['console', /playstation|\bps[345]\b|xbox|nintendo|steam ?deck/],
  ['tablet', /\bipad|\btab\b|tablet|kindle/],
  ['phone', /iphone|\bphone|pixel|galaxy|oneplus|redmi|xperia|\boppo\b|nothing phone/],
  ['laptop', /macbook|laptop|notebook|thinkpad|chromebook|\bxps\b|ideapad/],
  ['speaker', /speaker|sonos|homepod|\becho\b|alexa|google ?home|nest ?(?:mini|audio|hub)/],
  ['printer', /printer|laserjet|officejet|deskjet|envy \d|epson|\bbrother\b|\bbrw[0-9a-f]{6,}/],
  ['light', /\blights?\b|\blamp\b|\bbulb\b|philips hue|\bhue\b|\bwled\b/],
  ['plug', /\bplug\b|\bsocket\b|tasmota|shelly/],
  ['storage', /\bnas\b|synology|diskstation|qnap|truenas|\bserver\b/],
  ['computer', /desktop|\bpc\b|imac|mac ?mini|mac ?studio|\bstudio mac\b|workstation|\bnuc\b|raspberry ?pi/],
];

/** The kind its name gives away; undefined when it doesn't say. */
export function deviceKind(name: string | undefined): DeviceKind | undefined {
  if (name === undefined) return undefined;
  const words = name.toLowerCase().replace(/[-_.]+/g, ' ');
  return KINDS.find(([, says]) => says.test(words))?.[0];
}
