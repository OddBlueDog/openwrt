// The internet's ball on the traffic map, as the graphics chip draws it
// (ball.ts): a sum over each pixel. `milk` is how much of it is milk (Smart
// Queue looks after the line): white, slowly stirred, and what lands in it
// makes ripples. Without it, a dark glass ball with a circuit on its shell
// and threads of light inside, which goes from blue to red as the internet's
// answers get later (`upset`). Traffic's own colours are the theme's.
export const BALL_SHADER = `precision highp float;
uniform float px, time, clock, upset, flow, tilt, spin, milk, night, side, lost, mono;
uniform vec3 downInk, upInk;
uniform vec2 mid, level;
uniform sampler2D lines, order;
uniform vec4 hits[10];
uniform float ways[10];

float hash(vec3 p) { p = fract(p * .3183099 + vec3(.1, .13, .17)); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
float noise(vec3 x) {
  vec3 i = floor(x), f = fract(x);
  f = f * f * (3. - 2. * f);
  return mix(mix(mix(hash(i), hash(i + vec3(1, 0, 0)), f.x), mix(hash(i + vec3(0, 1, 0)), hash(i + vec3(1, 1, 0)), f.x), f.y),
             mix(mix(hash(i + vec3(0, 0, 1)), hash(i + vec3(1, 0, 1)), f.x), mix(hash(i + vec3(0, 1, 1)), hash(i + vec3(1, 1, 1)), f.x), f.y), f.z);
}
// a point of the ball as its longitude and latitude, turned as it is now
vec2 place(vec3 v, float s) {
  float y = v.y * cos(tilt) + v.z * sin(tilt), z = v.z * cos(tilt) - v.y * sin(tilt);
  return vec2(atan(v.x, z) - s, asin(clamp(y, -1., 1.)));
}
// the circuit there: line, its glow, node, and the light running along it
vec4 circuit(vec3 v) {
  vec2 uv = place(v, spin) * vec2(.15915494, .31830989) + vec2(0., .5);
  vec3 l = texture2D(lines, uv).rgb, o = texture2D(order, uv).rgb;
  float run = mod(clock * (4. + 6. * o.b) + o.g * 40., 24.) - o.r * 32.;
  return vec4(l, run > 0. ? exp(-run * .8) : 0.);
}
// belts of small marks on a ball inside the ball, which turns the other way
float marks(vec3 v) {
  vec2 at = place(v, -spin * 1.8);
  float belt = floor(at.y / .3 + .5);
  if (abs(belt) > 2.) return 0.;
  vec2 cell = vec2((at.x + belt * time * .05) * 9.5, (at.y - belt * .3) / .15 + .5);
  float id = floor(cell.x);
  vec2 f = vec2(fract(cell.x) * 1.5, cell.y);
  if (f.x > 1. || f.y < 0. || f.y > 1.) return 0.;
  vec2 bit = floor(f * vec2(5., 5.));
  bit.x = abs(bit.x - 2.);
  float on = step(.48, hash(vec3(bit, mod(id, 61.) + belt * 7. + floor(time * .7 + hash(vec3(id, belt, 3.)) * 9.) * 3.)));
  vec2 e = fract(f * 5.);
  return on * smoothstep(0., .22, e.x) * smoothstep(1., .78, e.x) * smoothstep(0., .22, e.y) * smoothstep(1., .78, e.y);
}

float cloud(vec3 p) { return noise(p) * .56 + noise(p * 2.03 + 5.1) * .29 + noise(p * 4.1 + 11.7) * .15; }

// The ball while Smart Queue looks after the line: warm milk behind glass. Slow swirls, a
// faint circuit below the surface, and traffic that lands in it like drops, with ripples.
vec3 milky(vec2 p, float d) {
  vec3 DOWN = mix(downInk, vec3(1.), .35), UP = mix(upInk, vec3(1.), .30);
  float h = sqrt(max(0., 1. - d * d));
  vec3 n = vec3(p, h);
  // the surface, moved by what lands on it
  vec3 bumped = n;
  vec3 ink = vec3(0.);
  float inked = 0., most = 0.;
  for (int i = 0; i < 10; i++) {
    float age = hits[i].w;
    if (age >= 1.) continue;
    float a = acos(clamp(dot(n, hits[i].xyz), -1., 1.));
    float front = age * 1.05;
    float ring = sin((a - front) * 34.) * exp(-pow((a - front * .72) / (.05 + .24 * age), 2.)) * pow(1. - age, 1.5) * smoothstep(0., .04, age);
    vec3 along = n * dot(n, hits[i].xyz) - hits[i].xyz;
    bumped += along / max(length(along), .02) * ring * .46;
    // its colour spreads, then the milk takes it
    float edge = (noise(n * 7. + float(i) * 3.7 + time * .3) - .5) * .16 * age;
    float spot = exp(-pow(max(a + edge, 0.) / (.05 + .20 * age), 2.)) * pow(1. - age, 1.35);
    ink += (ways[i] < .5 ? DOWN : UP) * spot * spot;
    inked += spot * spot;
    most = max(most, spot);
  }
  bumped = normalize(bumped);

  // swirls: cream, a little blue, a little lilac, folded into each other
  vec2 at = place(n, spin * .55);
  vec3 u = vec3(cos(at.x) * cos(at.y), sin(at.y), sin(at.x) * cos(at.y));
  // broad bands round the ball, pulled out and folded over as they turn
  vec3 fold = vec3(cloud(u * 1.3 + vec3(0., clock * .10, 0.)), cloud(u * 1.3 + vec3(4.7, -clock * .08, 2.1)), cloud(u * 1.3 + vec3(9.2, 1.3, clock * .09))) - .5;
  vec3 pulled = vec3(u.x * .9, u.y * 2.7, u.z * .9) + fold * vec3(2.4, 3.4, 2.4);
  float swirl = cloud(pulled + vec3(0., 0., clock * .05));
  float fine = cloud(pulled * vec3(1.6, 2.4, 1.6) + fold * 2.2 + 3.);
  float deep = cloud(vec3(p * 1.5, -h) + fold * 1.3 + 7.);
  vec3 CREAM = vec3(1., .982, .945), PALE = vec3(.775, .845, .965), LILAC = vec3(.875, .84, .965);
  vec3 col = mix(CREAM, PALE, smoothstep(.43, .61, swirl) * .82);
  col = mix(col, LILAC, smoothstep(.50, .64, fine) * smoothstep(.62, .40, swirl) * .6);
  // bright threads where two bands meet, as when milk is stirred
  float meet = 1. - abs(2. * smoothstep(.40, .62, swirl) - 1.);
  col = mix(col, vec3(1.), pow(meet, 3.) * .75);
  col = mix(col, vec3(1.), pow(1. - abs(2. * smoothstep(.40, .60, fine) - 1.), 6.) * .4);
  col = mix(col, vec3(1., .995, .985), smoothstep(.55, .30, deep) * .35);
  col *= .955;

  // the heart shows through as a soft lamp
  float beat = 1. + .06 * sin(time * 1.5) + .16 * flow;
  col += vec3(1., .99, .97) * exp(-d * d * 6. / beat) * (.05 + .06 * flow);

  // what the tubes carry colours the milk where they join
  for (int i = 0; i < 2; i++) {
    float s = i == 0 ? 1. : -1.;
    float use = i == 0 ? level.x : level.y;
    vec2 m = p - vec2(.92 * side, .40 * s);
    float md = length(m);
    float pull = cloud(vec3(m / max(md, .001) * 1.6, md * 4.2 + s * time * .8) + fold * .9);
    float tint = use * (exp(-md * md * 13.) * .55 + smoothstep(.44, .74, pull) * exp(-md * 2.7) * .75);
    col = mix(col, i == 0 ? DOWN : UP, clamp(tint, 0., .8));
  }
  col = mix(col, ink / max(inked, .001), clamp(most * .8, 0., .8));

  // light from the top left; milk lets it through, so the far edge glows a little warm
  vec3 sun = normalize(vec3(-.50, .62, .60));
  float lit = dot(bumped, sun);
  float soft = smoothstep(-.95, 1.05, lit);
  vec3 shade = mix(mix(vec3(.60, .64, .80), vec3(.44, .48, .68), night), vec3(1.), soft);
  col *= shade;
  col += vec3(1., .80, .62) * pow(max(dot(n, normalize(vec3(.62, -.70, .28))), 0.), 5.) * .12;
  col += vec3(.75, .86, 1.) * pow(d, 7.) * (.07 + .15 * night);
  col = mix(col, vec3(.60, .69, .95), pow(d, 18.) * .5); // the glass's edge
  col += vec3(1.) * pow(d, 60.) * .35 * smoothstep(-.4, .8, lit);
  // a window's shine, soft and sharp, and its small echo below
  float shine = max(dot(bumped, normalize(vec3(-.42, .60, .68))), 0.);
  col += vec3(1.) * (pow(shine, 300.) * .8 + pow(shine, 30.) * .13);
  col += vec3(1.) * pow(max(dot(bumped, normalize(vec3(.46, -.66, .59))), 0.), 180.) * .22;
  return clamp(col, 0., 1.);
}

void main() {
  vec2 p = (gl_FragCoord.xy - mid) / px;
  float d = length(p);
  vec3 ICE = mix(vec3(.36, .90, 1.), vec3(1., .78, .40), upset);
  vec3 SEA = mix(vec3(.07, .34, 1.), vec3(1., .27, .04), upset);
  vec3 VIO = mix(vec3(.47, .15, 1.), vec3(.95, .06, .14), upset);
  vec3 DOWN = downInk, UP = upInk;
  vec2 way = p / max(d, .001);

  float pour = milk <= 0. ? 0. : milk >= 1. ? 1. : smoothstep(0., .35, milk * 1.35 - .8 * noise(vec3(p * 2.6, time * .3)) - .2 * noise(vec3(p * 7., time * .5)));
  // the light round it, in slow flares
  float flare = noise(vec3(way * 2.1, time * .25 + d)) * .65 + noise(vec3(way * 5.2, time * .4 - d * 2.)) * .35;
  float out1 = max(d - 1., 0.);
  float airA = smoothstep(1.35, 1.06, d) * (.5 * exp(-out1 * 22.) + 1.05 * flare * flare * exp(-out1 * 7.)) * (.7 + .3 * flow);
  vec3 air = mix(mix(ICE, SEA, .75), VIO, smoothstep(1., 1.22, d));

  float calmA = smoothstep(1.35, 1.02, d) * mix(.30 * exp(-out1 * 11.) + .05 * flare, .50 * exp(-out1 * 8.) + .25 * flare * flare, night);
  airA = mix(airA, calmA, milk);
  air = mix(air, mix(vec3(.50, .62, .98), vec3(.78, .86, 1.), night), milk);

  vec3 col = vec3(0.);
  if (d < 1.03 && pour < 1.) {
    float h = sqrt(max(0., 1. - d * d));
    vec3 n = vec3(p, h);
    col = mix(mix(vec3(.012, .012, .07), vec3(.06, .008, .012), upset), mix(vec3(.015, .05, .22), vec3(.20, .035, .01), upset), d * d);

    // the plasma: threads of light from the heart to the glass
    vec2 bent = p * (.84 + .16 * d * d);
    float dz = 2. * h / 64.;
    float z = h - dz * fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453);
    vec3 sum = vec3(0.);
    float quick = .55 + .8 * upset + .35 * flow;
    for (int i = 0; i < 64; i++) {
      vec3 q = vec3(bent, z);
      float r = length(q);
      vec3 u = q / max(r, .001);
      u = vec3(place(u, spin * .4), u.z);
      u = vec3(cos(u.x) * cos(u.y), sin(u.y), sin(u.x) * cos(u.y));
      vec2 k = vec2(noise(u * 2.6 + vec3(3.1, time * .3 * quick, r * 1.5 - clock * .5)), noise(u * 2.6 + vec3(-7.3, 5.2 - time * .24 * quick, r * 1.5 + 9. - clock * .5))) - .5;
      float thread = exp(-dot(k, k) * (520. + 900. * r));
      float reach = smoothstep(1., .7, r) * (.5 + 1.1 * exp(-r * 3.));
      sum += (mix(ICE, VIO, smoothstep(.2, .85, r)) * thread * reach * 7. + SEA * pow(noise(q * 3.2 + vec3(0., -time * .2, 0.)), 3.) * exp(-r * 2.4) * .8) * dz;
      z -= dz;
    }
    col += sum * (.75 + .55 * flow);

    // the heart
    float beat = 1. + .1 * sin(time * (1.7 + 3. * upset)) + .22 * flow;
    float hd = d / beat;
    col += vec3(1.) * exp(-hd * hd * 240.) * 2. + ICE * exp(-hd * hd * 60.) * .7 + SEA * exp(-hd * hd * 9.) * .3;

    // the far side of the shell, through the glass
    vec4 far = circuit(vec3(p, -h));
    col += (VIO * .30 + SEA * .10) * (far.x + .7 * far.y) + VIO * far.w * far.x * .8;

    // the ball inside, near side and far
    float in2 = .7 * .7 - d * d;
    if (in2 > 0.) {
      float hi = sqrt(in2);
      col += ICE * marks(vec3(p, hi) / .7) * (.30 + .28 * smoothstep(.2, .7, d));
      col += VIO * marks(vec3(p, -hi) / .7) * .26;
    }

    // the near side
    vec4 near = circuit(n);
    float turnaway = .42 + 1.1 * pow(1. - h, 1.4);
    col += SEA * near.y * .42 * turnaway + mix(SEA, ICE, .4) * near.x * .8 * turnaway + ICE * near.z * .8;
    col += near.w * (mix(ICE, vec3(1.), .55) * near.x * 1.5 + ICE * near.y * .7);

    // where traffic lands or leaves: a wave runs out along the lines
    for (int i = 0; i < 10; i++) {
      float age = hits[i].w;
      if (age >= 1.) continue;
      vec3 tint = ways[i] < .5 ? DOWN : UP;
      float a = acos(clamp(dot(n, hits[i].xyz), -1., 1.));
      float w = (a - age * 1.15) / (.07 + .09 * age);
      float wave = exp(-w * w) * pow(1. - age, 1.6);
      col += tint * wave * (near.x * 3. + near.y * 1.3 + .07);
      col += mix(tint, vec3(1.), .4) * exp(-a * a * 420.) * pow(1. - age, 3.) * 1.1;
    }

    // each tube drinks from the side it leaves by, or pours into it
    for (int i = 0; i < 2; i++) {
      float s = i == 0 ? 1. : -1.;
      float use = i == 0 ? level.x : level.y;
      vec3 tint = i == 0 ? DOWN : UP;
      vec2 m = p - vec2(.90 * side, .40 * s);
      float md = length(m);
      float pull = noise(vec3(m / max(md, .001) * 2.3, md * 7. + s * time * 1.7)) * noise(vec3(m / max(md, .001) * 5., md * 11. + s * time * 2.6 + 4.));
      col += tint * use * (exp(-md * md * 9.) * .42 + pull * exp(-md * 3.) * 1.9);
    }

    // the glass: an edge that takes the light, a window's shine, and what bounces up from below
    float rim = pow(d, 9.);
    col += SEA * rim * .6 + ICE * pow(d, 40.) * 1. + VIO * pow(d, 5.) * .16 * (.5 + .5 * sin(atan(p.y, p.x) * 2. + time * .35));
    float shine = max(dot(n, normalize(vec3(-.46, .66, .60))), 0.);
    col += vec3(.82, .93, 1.) * (pow(shine, 130.) * .5 + pow(shine, 16.) * .07);
    col += mix(ICE, VIO, .4) * pow(max(dot(n, normalize(vec3(.35, -.86, .30))), 0.), 22.) * .22;
    col = 1. - exp(-col * 1.35);
  }
  if (d < 1.03 && pour > 0.) col = mix(col, milky(p, min(d, 1.)), pour);
  col = mix(col, vec3(dot(col, vec3(.30, .55, .15))), mono * (1. - upset));
  air = mix(air, vec3(dot(air, vec3(.30, .55, .15))), mono * (1. - upset));
  col = mix(col, vec3(dot(col, vec3(.30, .55, .15))) * vec3(.62, .65, .72), lost * .9);
  airA *= 1. - .85 * lost;
  float in1 = smoothstep(1. + 1. / px, 1. - 1. / px, d);
  vec4 c = mix(vec4(air * airA, airA), vec4(col, 1.), in1);
  c.rgb += (fract(sin(dot(gl_FragCoord.xy, vec2(39.3, 11.1))) * 9173.7) - .5) / 255. * c.a;
  gl_FragColor = clamp(c, 0., 1.);
}
`;
