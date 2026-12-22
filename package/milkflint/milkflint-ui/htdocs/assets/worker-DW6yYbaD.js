(function(){let e=([e,t,n],r=1)=>`rgb(${e.toFixed(0)} ${t.toFixed(0)} ${n.toFixed(0)} / ${Math.max(0,Math.min(1,r)).toFixed(3)})`,t=(e,t,n,r=1)=>`oklch(${e.toFixed(2)}% ${t.toFixed(4)} ${n.toFixed(1)} / ${Math.max(0,Math.min(1,r)).toFixed(3)})`,n=[0,1],r=[-30,30],i=[-58,12];function a({ball:e,stone:t,side:n}){let r=e.r/94,i=t.size/240;return{ball:e,stone:t,side:n,tubeEnd:(Math.abs(t.x-e.x)-80*i)/r,fromBall:(t,i)=>({x:e.x+n*r*t,y:e.y+r*i}),fromStone:(e,r)=>({x:t.x+n*i*e,y:t.y+i*r})}}let o=(e,t)=>i[e]+12.5*t,s=e=>e===0?72:-72,c=e=>e===0?-1:1;function l(e,t,n,r){return e.fromStone(s(t)+c(t)*(13+9.5*r),o(t,n))}function u(e,t,n,i=0){return e.fromBall(112+(e.tubeEnd-112)*n,r[t]+i)}function d(e){let t=Math.ceil(e/2),n=(e,t,n)=>{let r=(t-e-12*(n-1))/n;return Array.from({length:n},(t,n)=>[e+n*(r+12),e+n*(r+12)+r])};return[...n(208,332,t),...n(28,152,e-t)]}let f=e=>(e.tubeEnd-126+14)*e.ball.r/94;function p(e,t,n){let i=n%2==0?4:-4;if(t===0)return e.fromBall(Math.max(126,e.tubeEnd-10-9*n),r[0]-i);let a=134+9*n;return e.fromBall(a,r[1]-i)}let m=(e,t)=>(10+9*t)*e.ball.r/94;function h(e,t){let n=Math.max(0,e.tubeEnd-126-14)/9,r=t===1?160*(e.stone.size/240)/(e.ball.r/94)/9:0;return Math.max(4,Math.floor(n+r))}let g=[{fine:1,every:1},{fine:.75,every:1},{fine:.5,every:1},{fine:.5,every:2},{fine:.5,every:3}],_={fine:.5,every:0};function v(){let e=0,t,n,[r,i]=[0,0];return{step(a){if(t!==void 0||(r+=a,i++,r<2))return;let o=r/i;[r,i]=[0,0],n!==void 0&&o>n*.9?t=g[0]:(n=void 0,!(o<=.027)&&(e<g.length-1?(e++,n=o):o>.04&&(t=_)))},now:()=>t??g[e]??_}}let y=[255,255,255],b=[0,0,0],x=e=>(`toDataURL`in e,e.getContext(`2d`));function S(e,t){return typeof document>`u`?new OffscreenCanvas(e,t):Object.assign(document.createElement(`canvas`),{width:e,height:t})}let C=(e,t,n)=>{let r=Math.max(0,Math.min(1,n));return[e[0]+(t[0]-e[0])*r,e[1]+(t[1]-e[1])*r,e[2]+(t[2]-e[2])*r]},w=e,T=e=>w(y,e),E=e=>w(b,e),D=2*Math.PI,O=1.36,k=.42;function A(e){let t=e;return()=>(t=t*16807%2147483647,t/2147483647)}let j=Array.from({length:34},(e,t)=>{let n=.86*(1-(2*t+1)/34);return[t*2.399963,n,Math.sqrt(1-n*n)]});function M(e){let t=Math.PI/24,n=/* @__PURE__ */ new Set,r=[];for(let i=0;i<420&&r.length<92;i++){let[i,a]=[Math.floor(e()*48),Math.floor(e()*19)-9],o=e()<.5?1:-1,s=5+Math.floor(e()*12),c=[],[l,u]=[2+Math.floor(e()*3),0],d=()=>`${(i+96)%48},${a}`;for(;c.length<s&&Math.abs(a)<=9&&!n.has(d());)n.add(d()),c.push([i*t,a*t]),l===0&&(u=u===0?e()<.5?1:-1:0,l=u===0?2+Math.floor(e()*4):1+Math.floor(e()*2)),(u===0||e()<.7)&&(i+=o),a+=u,l--;c.length>=3&&r.push({points:c,at:e(),pace:e()})}return r}let N=/swiftshader|llvmpipe|softpipe|software|basic render/i;function P(e){let t=e.getExtension(`WEBGL_debug_renderer_info`);return N.test(String(e.getParameter(t===null?e.RENDERER:t.UNMASKED_RENDERER_WEBGL)))}function F(e){let t=S(1,1),n=(`toDataURL`in t,t.getContext(`webgl`,{alpha:!0,premultipliedAlpha:!0,antialias:!1,failIfMajorPerformanceCaveat:!0,preserveDrawingBuffer:!0}));if(n===null)return;let r=()=>{n.getExtension(`WEBGL_lose_context`)?.loseContext()};if(P(n)){r();return}let i=n.createProgram();for(let[e,t]of[[n.VERTEX_SHADER,`attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }`],[n.FRAGMENT_SHADER,`precision highp float;
uniform float px, time, clock, boil, beat, upset, flow, tilt, spin, stir, core, inner, milk, night, side, lost, mono;
uniform vec3 downInk, upInk;
uniform vec2 mid, level;
uniform sampler2D lines, order;
uniform vec4 hits[10];
uniform float ways[10];

float hash(vec3 p) { p = fract(p * .3183099 + vec3(.1, .13, .17)); p *= 17.; return fract(p.x * p.y * p.z * (p.x + p.y + p.z)); }
// the hash at a cell's eight corners, and between them: the corners share their parts, so each is worked out once
float noise(vec3 x) {
  vec3 i = floor(x), f = fract(x);
  f = f * f * (3. - 2. * f);
  vec3 a = fract(i * .3183099 + vec3(.1, .13, .17)) * 17., b = fract((i + 1.) * .3183099 + vec3(.1, .13, .17)) * 17.;
  vec4 u = vec4(a.x, b.x, a.x, b.x), v = vec4(a.y, a.y, b.y, b.y), times = u * v, plus = u + v;
  vec4 four = mix(fract(times * a.z * (plus + a.z)), fract(times * b.z * (plus + b.z)), f.z);
  vec2 two = mix(four.xz, four.yw, f.x);
  return mix(two.x, two.y, f.y);
}
// the cosine and sine of an angle, and of the tilt
vec2 turn(float a) { return vec2(cos(a), sin(a)); }
vec2 lean;
// a point of the ball as its longitude and latitude, turned as it is now
vec2 place(vec3 v, float s) {
  float y = v.y * lean.x + v.z * lean.y, z = v.z * lean.x - v.y * lean.y;
  return vec2(atan(v.x, z) - s, asin(clamp(y, -1., 1.)));
}
// where that is on the ball at rest: the same turn, without going by angles and back
vec3 turned(vec3 v, vec2 s) {
  float y = v.y * lean.x + v.z * lean.y, z = v.z * lean.x - v.y * lean.y;
  return vec3(z * s.x + v.x * s.y, y, v.x * s.x - z * s.y);
}
// the circuit there: line, its glow, node, and the light running along it
vec4 circuit(vec3 v) {
  vec2 uv = place(v, spin) * vec2(.15915494, .31830989) + vec2(0., .5);
  vec3 l = texture2D(lines, uv).rgb, o = texture2D(order, uv).rgb;
  float run = mod(clock * (4. + 6. * o.b) + o.g * 40., 24.) - o.r * 32.;
  return vec4(l, run > 0. ? exp(-run * .8) : 0.);
}
// belts of small marks on a ball inside the ball, which turns the other way: sixty round it, so they meet
float marks(vec3 v) {
  vec2 at = place(v, -inner);
  float belt = floor(at.y / .3 + .5);
  if (abs(belt) > 2.) return 0.;
  vec2 cell = vec2((at.x + belt * time * .05) * 9.54929659, (at.y - belt * .3) / .15 + .5);
  float id = mod(floor(cell.x), 60.);
  vec2 f = vec2(fract(cell.x) * 1.5, cell.y);
  if (f.x > 1. || f.y < 0. || f.y > 1.) return 0.;
  vec2 bit = floor(f * vec2(5., 5.));
  bit.x = abs(bit.x - 2.);
  float on = step(.48, hash(vec3(bit, id + belt * 7. + floor(time * .7 + hash(vec3(id, belt, 3.)) * 9.) * 3.)));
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
    // past its ring, and its colour
    if (a > .17 + 1.55 * age) continue;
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
  vec3 u = turned(n, turn(stir));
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
  float lamp = 1. + .06 * sin(time * 1.5) + .16 * flow;
  col += vec3(1., .99, .97) * exp(-d * d * 6. / lamp) * (.05 + .06 * flow);

  // what the tubes carry colours the milk where they join
  for (int i = 0; i < 2; i++) {
    float s = i == 0 ? 1. : -1.;
    float use = i == 0 ? level.x : level.y;
    vec2 m = p - vec2(.92 * side, .40 * s);
    float md = length(m);
    if (use * exp(-md * 2.7) < .002) continue;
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
  // past its light there's nothing
  if (d >= 1.35) { gl_FragColor = vec4(0.); return; }
  lean = turn(tilt);
  // how much of this is the ball: all, but for a pixel at its edge, and the light round it
  float in1 = smoothstep(1. + 1. / px, 1. - 1. / px, d);
  bool ball = in1 > 0. && d < 1.03;
  vec3 ICE = mix(vec3(.36, .90, 1.), vec3(1., .78, .40), upset);
  vec3 SEA = mix(vec3(.07, .34, 1.), vec3(1., .27, .04), upset);
  vec3 VIO = mix(vec3(.47, .15, 1.), vec3(.95, .06, .14), upset);
  vec3 DOWN = downInk, UP = upInk;
  vec2 way = p / max(d, .001);

  float pour = !ball || milk <= 0. ? 0. : milk >= 1. ? 1. : smoothstep(0., .35, milk * 1.35 - .8 * noise(vec3(p * 2.6, time * .3)) - .2 * noise(vec3(p * 7., time * .5)));
  // the light round it, in slow flares
  float airA = 0.;
  vec3 air = vec3(0.);
  if (in1 < 1.) {
    float flare = noise(vec3(way * 2.1, time * .25 + d)) * .65 + noise(vec3(way * 5.2, time * .4 - d * 2.)) * .35;
    float out1 = max(d - 1., 0.);
    airA = smoothstep(1.35, 1.06, d) * (.5 * exp(-out1 * 22.) + 1.05 * flare * flare * exp(-out1 * 7.)) * (.7 + .3 * flow);
    air = mix(mix(ICE, SEA, .75), VIO, smoothstep(1., 1.22, d));
    float calmA = smoothstep(1.35, 1.02, d) * mix(.30 * exp(-out1 * 11.) + .05 * flare, .50 * exp(-out1 * 8.) + .25 * flare * flare, night);
    airA = mix(airA, calmA, milk);
    air = mix(air, mix(vec3(.50, .62, .98), vec3(.78, .86, 1.), night), milk);
  }

  vec3 col = vec3(0.);
  if (ball && pour < 1.) {
    float h = sqrt(max(0., 1. - d * d));
    vec3 n = vec3(p, h);
    col = mix(mix(vec3(.012, .012, .07), vec3(.06, .008, .012), upset), mix(vec3(.015, .05, .22), vec3(.20, .035, .01), upset), d * d);

    // the plasma: threads of light from the heart to the glass
    vec2 bent = p * (.84 + .16 * d * d);
    float dz = 2. * h / 64.;
    float z = h - dz * fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453);
    vec3 sum = vec3(0.);
    // the ray through it, turned with the light inside: from one step to the next only how deep it is changes
    vec2 by = turn(core);
    vec3 from = turned(vec3(bent, 0.), by), into = turned(vec3(0., 0., 1.), by);
    for (int i = 0; i < 32; i++) {
      // the fog they're in is soft: once for every two steps, midway between them, is as good
      vec3 q = vec3(bent, z - .5 * dz);
      float fog = noise(q * 3.2 + vec3(0., -time * .2, 0.));
      sum += SEA * fog * fog * fog * exp(-length(q) * 2.4) * 1.6 * dz;
      for (int j = 0; j < 2; j++) {
        float r = length(vec3(bent, z));
        vec3 u = (from + into * z) / max(r, .001) * 2.6;
        z -= dz;
        if (r >= 1.) continue;
        // a thread is where two noises are both near their middle: with the first one far off, the other can't make one
        float thin = 520. + 900. * r, one = noise(u + vec3(3.1, boil * .3, r * 1.5 - clock * .5)) - .5;
        if (one * one * thin > 9.) continue;
        float two = noise(u + vec3(-7.3, 5.2 - boil * .24, r * 1.5 + 9. - clock * .5)) - .5;
        float reach = smoothstep(1., .7, r) * (.5 + 1.1 * exp(-r * 3.));
        sum += mix(ICE, VIO, smoothstep(.2, .85, r)) * exp(-(one * one + two * two) * thin) * reach * 7. * dz;
      }
    }
    col += sum * (.75 + .55 * flow);

    // the heart
    float hd = d / (1. + .1 * sin(beat) + .22 * flow);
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
  if (ball && pour > 0.) col = mix(col, milky(p, min(d, 1.)), pour);
  col = mix(col, vec3(dot(col, vec3(.30, .55, .15))), mono * (1. - upset));
  air = mix(air, vec3(dot(air, vec3(.30, .55, .15))), mono * (1. - upset));
  col = mix(col, vec3(dot(col, vec3(.30, .55, .15))) * vec3(.62, .65, .72), lost * .9);
  airA *= 1. - .85 * lost;
  vec4 c = mix(vec4(air * airA, airA), vec4(col, 1.), in1);
  c.rgb += (fract(sin(dot(gl_FragCoord.xy, vec2(39.3, 11.1))) * 9173.7) - .5) / 255. * c.a;
  gl_FragColor = clamp(c, 0., 1.);
}
`]]){let a=n.createShader(e);if(a===null){r();return}n.shaderSource(a,t),n.compileShader(a),n.attachShader(i,a)}if(n.linkProgram(i),n.getProgramParameter(i,n.LINK_STATUS)!==!0){r();return}n.useProgram(i),n.bindBuffer(n.ARRAY_BUFFER,n.createBuffer()),n.bufferData(n.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),n.STATIC_DRAW);let a=n.getAttribLocation(i,`at`);n.enableVertexAttribArray(a),n.vertexAttribPointer(a,2,n.FLOAT,!1,0,0);let[o,s]=[2048,1024],c=e.map(e=>e.points.map(([e,t])=>[e/(2*Math.PI)*o,(.5-t/Math.PI)*s])),l=t=>{let n=S(o,s),r=x(n);if(r===null)return n;r.fillStyle=w([0,0,0]),r.fillRect(0,0,o,s),r.lineCap=`round`,r.lineJoin=`round`;for(let[n,i]of e.entries())for(let e of[-o,0,o])t(r,(c[n]??[]).map(([t,n])=>[t+e,n]),i);return n},u=(e,t)=>{e.beginPath();for(let[n,r]of t)e.lineTo(n,r);e.stroke()},d=l((e,t)=>{e.globalCompositeOperation=`lighter`;for(let[n,r]of[[30,10],[22,16],[15,26],[9,50],[5,90]])e.lineWidth=n,e.strokeStyle=w([0,r,0]),u(e,t);e.lineWidth=3.4,e.strokeStyle=w([255,0,0]),u(e,t);for(let n of[t[0],t[t.length-1]])for(let[t,r]of[[13,[0,50,30]],[6.5,[60,90,255]]])n!==void 0&&(e.beginPath(),e.arc(...n,t,0,7),e.fillStyle=w(r),e.fill())}),f=l((e,t,n)=>{e.lineWidth=34,e.lineCap=`butt`;for(let r=1;r<t.length;r++){let[i,a]=[t[r-1],t[r]];if(i===void 0||a===void 0)continue;let o=e=>[i[0]+(a[0]-i[0])*e,i[1]+(a[1]-i[1])*e];for(let t=0;t<8;t++){let i=(r-1+(t+.5)/8)/32*255;e.strokeStyle=w([i,n.at*255,n.pace*255]),u(e,[o(t/8),o((t+1.3)/8)])}}});for(let[e,t]of[d,f].entries())n.activeTexture(n.TEXTURE0+e),n.bindTexture(n.TEXTURE_2D,n.createTexture()),n.pixelStorei(n.UNPACK_FLIP_Y_WEBGL,!0),n.texImage2D(n.TEXTURE_2D,0,n.RGB,n.RGB,n.UNSIGNED_BYTE,t),n.texParameteri(n.TEXTURE_2D,n.TEXTURE_WRAP_S,n.REPEAT),n.texParameteri(n.TEXTURE_2D,n.TEXTURE_WRAP_T,n.CLAMP_TO_EDGE),n.texParameteri(n.TEXTURE_2D,n.TEXTURE_MIN_FILTER,n.LINEAR),n.texParameteri(n.TEXTURE_2D,n.TEXTURE_MAG_FILTER,e===0?n.LINEAR:n.NEAREST);let p=/* @__PURE__ */ new Map,m=e=>(p.has(e)||p.set(e,n.getUniformLocation(i,e)),p.get(e)??null);n.uniform1i(m(`lines`),0),n.uniform1i(m(`order`),1);let h=`here`,g=(e,n)=>{t.addEventListener(e,n)};return g(`webglcontextlost`,e=>{e.preventDefault(),h=`lost`}),g(`webglcontextrestored`,()=>{h=`back`}),{canvas:t,state:()=>h,paint(e,r,i,a,o,[s,c]){t.width!==e&&(t.width=e,t.height=e,n.viewport(0,0,e,e)),n.clearColor(0,0,0,0),n.clear(n.COLOR_BUFFER_BIT),n.uniform1f(m(`px`),e/2/O),n.uniform2f(m(`mid`),e/2,e/2);for(let[e,t]of Object.entries(r))n.uniform1f(m(e),t);n.uniform2f(m(`level`),...i),n.uniform3f(m(`downInk`),s[0]/255,s[1]/255,s[2]/255),n.uniform3f(m(`upInk`),c[0]/255,c[1]/255,c[2]/255),n.uniform4fv(m(`hits`),a),n.uniform1fv(m(`ways`),o),n.drawArrays(n.TRIANGLES,0,3)},stop(){n.getExtension(`WEBGL_lose_context`)?.loseContext()}}}let I=[{r:1.17,lean:1.2,roll:.36,pace:.34,parts:[[0,2.9],[3,3.08],[3.18,6],[6.08,6.2]],thick:1.6},{r:1.25,lean:1.3,roll:-.5,pace:-.23,parts:[[0,1.5],[1.56,1.62],[1.68,4.4],[4.5,6.2]],thick:1}],L=I.map(e=>({...e,steps:e.parts.flatMap(([e,t])=>Array.from({length:40},(n,r)=>{let i=(t-e)/40,a=e+i*r,o=a+i*1.15;return{a,c0:Math.cos(a),s0:Math.sin(a),c1:Math.cos(o),s1:Math.sin(o),last:r===39}}))})),R=(e,t,n,r)=>t+(e-t)*Math.exp(-n*r);function z(e){let n=A(20261),i=M(n),a=F(i),o=Array.from({length:54},()=>({r:1.03+.27*n(),a:n()*7,lean:n()*3.2,roll:n()*6.3,pace:(.12+.3*n())*(n()<.5?1:-1),size:.4+.8*n()**2,wink:n()*7})).map(e=>({...e,cl:Math.cos(e.lean),sl:Math.sin(e.lean),cr:Math.cos(e.roll),sr:Math.sin(e.roll)})),s=Array.from({length:10},()=>({way:0,city:0,t:1})),c=/* @__PURE__ */ new Float32Array(40),l=/* @__PURE__ */ new Float32Array(10),u=e,[d,f,p]=[e,e,0],m,h=0,g=0,_=[0,0],[y,b]=[k,0],x=[0,0],S=!1,C=v(),w=0,T=1/0,E,N,P=()=>u*.16+b,z=()=>Math.min(1,.25+.75*Math.max(..._));function B([e,t,n]){let r=Math.cos(e+P())*n;return[Math.sin(e+P())*n,t*Math.cos(y)-r*Math.sin(y),r*Math.cos(y)+t*Math.sin(y)]}let V=e=>j[e%j.length]??[0,0,1];function H(e,n,r,i,a){let o=r+((r>270?385:415)-r)*h*(1-a);return t(e+9*a,(S?h:1)*n*(1-.6*a)*(1-g),o,i)}function ee(e){let t=m??1,n=Math.min(1,e/70),r=[{rings:[],motes:[]},{rings:[],motes:[]}];for(let t of L){let n=u*t.pace,[i,a,o,s]=[Math.cos(t.lean),Math.sin(t.lean),Math.cos(t.roll),Math.sin(t.roll)],[c,l]=[Math.cos(n),Math.sin(n)],d=t.r*e,[f,p]=[(c*o-l*i*s)*d,(-l*o-c*i*s)*d],[m,h]=[-(c*s+l*i*o)*d,(l*s-c*i*o)*d],g=[[],[]],_,[v,y,b,x]=[0,0,0,0];for(let{a:e,c0:r,s0:i,c1:o,s1:s,last:u}of t.steps){let d=+((i*c+r*l)*a>0),S=((-4*n-e)*-Math.sign(t.pace)%D+2*D)%D,C=Math.min(6,Math.floor(7*Math.exp(-S*.75)));_===void 0||d!==v||C!==y?(_?.lineTo(b,x),[v,y]=[d,C],_=g[v][y]??=new Path2D,_.moveTo(r*f+i*p,r*m+i*h)):_.lineTo(r*f+i*p,r*m+i*h),b=o*f+s*p,x=o*m+s*h,u&&(_.lineTo(b,x),_=void 0)}let[S,C]=[Math.cos(-4*n),Math.sin(-4*n)],w={x:S*f+C*p,y:S*m+C*h},T=Math.sin(-3*n)*a>0;r[0].rings.push({lines:g[0],bead:T?void 0:w}),r[1].rings.push({lines:g[1],bead:T?w:void 0})}for(let[i,a]of o.entries()){if(t>.5&&i%3!=0)continue;let o=a.a+u*a.pace,[s,c]=[Math.cos(o),Math.sin(o)],[l,d]=[c*a.cl,c*a.sl],f=(s*a.cr-l*a.sr)*a.r,p=-(s*a.sr+l*a.cr)*a.r;if(Math.hypot(f,p)>1&&Math.abs(f)>.55)continue;let m=d>0;r[+!!m].motes.push({x:f*e,y:p*e,r:a.size*n*(1+.35*d),alpha:(.3+.6*Math.abs(Math.sin(u*.9+a.wink)))*(m?.9:.45)})}return r}function U(e,{ball:t},{dark:n},{rings:r,motes:i},a){let o=m??1,s=Math.min(1,t.r/70),c=n?H(82,.12,225,1,o):H(56+8*o,.17,256,1,o);e.save(),e.translate(t.x,t.y),e.strokeStyle=c,e.fillStyle=c;let l=(t,n,r,i)=>{e.globalAlpha=i,e.beginPath(),e.arc(t,n,r,0,7),e.fill()};for(let[t,{lines:n,bead:i}]of r.entries()){for(let[r,i]of n.entries())i!==void 0&&(e.lineWidth=(I[t]?.thick??1)*s*(.7+.1*r),e.globalAlpha=(.2+.11*r)*(a?1:.5),e.stroke(i));i!==void 0&&l(i.x,i.y,2.3*s,.95)}for(let e of i)l(e.x,e.y,e.r,e.alpha);e.restore()}function W(e,{ball:t},{dark:n}){let r=m??1,{x:i,y:a,r:o}=t,s=e.createRadialGradient(i,a,o*.96,i,a,o*1.28);if(s.addColorStop(0,H(n?72:66,.15,256,n?.5:.36,r)),s.addColorStop(1,H(66,.15,276,0,r)),e.fillStyle=s,e.beginPath(),e.arc(i,a,o*1.28,0,7),e.fill(),e.beginPath(),e.arc(i,a,o,0,7),r<1){let t=e.createRadialGradient(i,a,0,i,a,o);t.addColorStop(0,H(94,.05,215,1,0)),t.addColorStop(.12,H(74,.15,235,1,0)),t.addColorStop(.42,H(34,.14,272,1,0)),t.addColorStop(.86,H(20,.08,272,1,0)),t.addColorStop(1,H(62,.16,250,1,0)),e.fillStyle=t,e.fill()}if(r>0){let t=e.createRadialGradient(i-o*.38,a-o*.44,o*.05,i,a,o*1.05);t.addColorStop(0,H(100,0,265,1,0)),t.addColorStop(.45,H(97,.006,265,1,0)),t.addColorStop(.8,H(90.5,.025,265,1,0)),t.addColorStop(1,H(77.5,.055,265,1,0)),e.globalAlpha=r,e.fillStyle=t,e.fill(),e.globalAlpha=1}}return{step(e,t){u+=e,T+=e,m=m===void 0?Number(t.milk):t.milk?Math.min(1,m+e/1.6):Math.max(0,m-e/1.1),h=R(h,t.late,1.6,e),g=R(g,Number(t.lost),2.4,e),_=t.level,d+=e*(.6+z()),f+=e*(.55+.8*h+.35*z()),p=(p+e*(1.7+3*h))%D,y=R(y,k+.24*x[1],3,e),b=R(b,.4*x[0],3,e);for(let t of s)t.t=Math.min(1,t.t+e/1.5);C.step(e),C.now().every===0&&a!==void 0&&(a.stop(),a=void 0)},settle(e){m=Number(e.milk),h=e.late,g=Number(e.lost),_=e.level,T=1/0},milk:()=>m??1,draw(e,t,n,r){if(S=n.mono,N=ee(t.ball.r),U(e,t,n,N[0],!1),a?.state()===`back`&&(a.stop(),a=F(i),[T,w]=[1/0,0]),a===void 0||a.state()===`lost`){W(e,t,n);return}let{x:o,y:v,r:b}=t.ball,x=O*b,{fine:k,every:A}=C.now();if((T>=.0092||E!==n)&&w++%A===0){[T,E]=[0,n];for(let[e,t]of s.entries())c.set([...B(V(t.city)),t.t],4*e),l[e]=t.way;let e=P(),i={time:u,clock:d,boil:f,beat:p,upset:h,flow:z(),tilt:y,spin:e%D,stir:e*.55%D,core:e*.4%D,inner:e*1.8%D,milk:m??1,night:Number(n.dark),side:t.side,lost:g,mono:Number(n.mono)};a.paint(Math.round(2*x*r*k),i,_,c,l,n.ways)}e.drawImage(a.canvas,o-x,v-x,2*x,2*x)},drawFront(e,t,n){N!==void 0&&U(e,t,n,N[1],!0)},city(e){let t=j.flatMap((t,n)=>{let[r,,i]=B(t);return i>.22&&r*e.side<.62?[n]:[]});return t[Math.floor(Math.random()*t.length)]??0},over({ball:e,side:t,fromBall:n},i,a,o){let[s,c]=B(V(a)),l=e.r/94,u=n(112,r[i]),d={x:e.x+s*e.r,y:e.y-c*e.r},f={x:d.x+(s*34+10*t)*l,y:d.y-(c*34+16)*l},p={x:u.x-52*l*t,y:u.y},m=1-o,h=(e,t,n,r)=>m*m*m*e+3*m*m*o*t+3*m*o*o*n+o*o*o*r;return{x:h(d.x,f.x,p.x,u.x),y:h(d.y,f.y,p.y,u.y)}},touch(e,t){let n=s.find(e=>e.t>=1);n!==void 0&&Object.assign(n,{way:e,city:t,t:0})},lookAt(e,t){x=[e,t]},stop(){a?.stop()}}}let B=[18,14],V=(e,t,n,r)=>t+(e-t)*Math.exp(-n*r),H=(e,t)=>Math.hypot(e.x-t.x,e.y-t.y)<9;function ee(e=Math.random){let t=[],r=[],i=()=>({lanes:Array.from({length:5},()=>[]),one:[],credit:0,turn:0,due:/* @__PURE__ */ new Map,slow:/* @__PURE__ */ new Map}),a=[i(),i()],o=()=>Array.from({length:5},()=>0),s=[o(),o()],c,l=0;function u(e,{senders:t,full:n,queue:r,slowing:i}){let a=t.map(t=>{let n=t.share[e];return n<=0?0:t.small?1.1:.35+B[e]*Math.min(1.5,n)**.75*.8});if(n[e]){let n=t.map(t=>!t.small&&t.share[e]*t.outside[e]>.2),o=t.reduce((t,r,i)=>t+(n[i]===!0?r.share[e]:0),0),s=a.reduce((e,r,i)=>e+(n[i]===!0?0:r*(t[i]?.small===!0?.25:1)),0),c=r===!0?i?1.5:.98:1.6;for(let[r,i]of t.entries())n[r]===!0&&(a[r]=Math.max(4,B[e]-s)*c*i.share[e]/o)}let o=a.reduce((e,t)=>e+t,0);return o>30?a.map(e=>e*30/o):a}function d(n,r,i,a,o){let s=e()>=r.outside[n],c=o.house(n,r.key);if(s&&c===void 0)return;if(s&&n===0&&l>=1){l--;return}let u=s?0:o.city(),d=n===0?s?o.waiting(0,r.lane,0):o.outside(0,u).at(0):c?.at(0)??o.waiting(1,r.lane,6),p={way:n,key:r.key,lane:r.lane,small:r.small,city:u,state:`in`,inside:s,s:0,off:(e()-.5)*(r.small?6:14),...d,vx:0,vy:0,light:0,gone:!1};n===0?s?p.state=`out`:g.onBall?.(0,u):c===void 0&&f(p,i,a,o),t.push(p)}function f(e,t,{queue:n,full:i,slowing:a},o){if(e.s=0,n===!0){let n=t.lanes[e.lane]??[];if(n.filter((t,n)=>H(t,o.waiting(e.way,e.lane,n))).length>=6||n.length>=12){t.slow.set(e.key,.45),a&&r.push({...o.waiting(e.way,e.lane,n.length),way:e.way,key:e.key,t:0}),e.light=-1;return}let i=e.small?n.findIndex(e=>!e.small):-1;n.splice(i===-1?n.length:i,0,e),e.state=`wait`}else if(n===!1&&i[e.way]){if(t.one.length>=o.singleHolds(e.way)){t.slow.set(e.key,.6),e.light=-1;return}t.one.push(e),e.state=`wait`}else e.state=`out`}function p(t,{senders:n},r){let i=n.map(e=>({s:e,much:e.key===t.key?0:e.share[0]*(1-e.outside[0])})).filter(({s:e,much:t})=>t>0&&r.house(0,e.key)!==void 0),a=e()*i.reduce((e,t)=>e+t.much,0),o=i.find(e=>(a-=e.much)<=0)?.s;t.s=0,o===void 0?t.state=`home`:([t.way,t.key,t.lane,t.state]=[0,o.key,o.lane,`out`],l=Math.min(10,l+1))}function m(e,t,n,{queue:r,full:i},a){t.credit=Math.min(1.2,t.credit+B[e]*n);for(let n=0;n<4&&t.credit>0;n++){let n;if(r===!0){let r=t.lanes.map(([t],n)=>{if(t!==void 0)return H(t,a.waiting(e,n,0))?t:void 0}),i=r.findIndex(e=>e?.small===!0);for(let e=1;e<=r.length&&i===-1;e++){let n=(t.turn+e)%r.length;r[n]!==void 0&&(t.turn=i=n)}n=t.lanes[i]?.shift()}else n=t.one.shift();if(n===void 0)break;if(t.credit-=n.small?.25:1,r===!0&&(s[e][n.lane]=1),n.state=`out`,n.s=0,e===1&&r===!1&&i[1]){let{long:e,far:t}=a.outside(1,n.city);n.s=Math.max(0,e-t-8)}}}function h(e,t,n,r,i){if(e.light=e.light<0?-1:V(e.light,+!e.gone,10,n),e.light<0||e.gone&&e.state===`wait`)return;let a,o=1e6,s=300*(e.small?1.6:1);if(e.state===`in`){let o=e.way===0?i.outside(0,e.city):i.house(1,e.key);if(o===void 0){e.gone=!0;return}let{far:s}=o;e.s+=(e.s<s?60+190*(e.s/s):270)*n,a=o.at(e.s),a.y+=e.off*(e.way===0?.8*Math.max(0,Math.min(1,(e.s-s)/40)):.25);let c=e.way===0&&r.queue===!1&&r.full[0];e.s>=o.long-(c?i.singleTail(t.one.length):6)&&(e.gone?e.light=-1:e.way===1&&e.inside?p(e,r,i):f(e,t,r,i))}else if(e.state===`out`){let t=e.way===0?i.house(0,e.key):i.outside(1,e.city);if(t===void 0){e.light=-1;return}let{far:c}=t,l=c===0?0:Math.max(0,e.s-(t.long-c));e.s===0&&!H(e,t.at(0))?o=s:e.s+=(e.way===0?260:l>0?250-190*Math.min(1,l/c):r.queue===!1&&r.full[1]?370:270)*n,a=t.at(e.s);let u=e.way===0?.25:.8*Math.max(0,Math.min(1,(t.long-c-e.s)/40))*Math.min(1,e.s/60);a.y+=e.off*u,e.s>=t.long&&(e.light=-1,e.way===1&&g.onBall?.(1,e.city))}else if(e.state===`home`)a=i.waiting(1,e.lane,6),o=s,H(e,a)&&(e.gone=!0);else{let n=t.lanes[e.lane]?.indexOf(e)??-1;a=n>=0?i.waiting(e.way,e.lane,n):i.single(e.way,Math.max(0,t.one.indexOf(e))),o=s}let c=1-Math.exp(-20*n),[l,u]=[e.x,e.y];e.x+=Math.sign(a.x-e.x)*Math.min(Math.abs(a.x-e.x)*c,o*n),e.y+=(a.y-e.y)*c;let d=1-Math.exp(-14*n),m=Math.max(n,.001);e.vx+=((e.x-l)/m-e.vx)*d,e.vy+=((e.y-u)/m-e.vy)*d}let g={get drops(){return t},get bursts(){return r},turns:s,onBall:void 0,step(o,l,f){if(l.queue!==c){for(let e of a)for(let t of[...e.one,...e.lanes.flat()])t.gone=!0;a=[i(),i()],c=l.queue}let p=new Set(l.senders.map(e=>e.key));for(let t of n){let n=a[t],r=u(t,l);for(let[i,a]of l.senders.entries()){let s=V(n.slow.get(a.key)??1,1,.7,o);n.slow.set(a.key,s);let c=(n.due.get(a.key)??e())+(r[i]??0)*s*o*(.8+.4*e());n.due.set(a.key,c>=1?c-1:c),c>=1&&d(t,a,n,l,f)}let i=e=>{let t=e.filter(e=>!p.has(e.key));for(let e of t)e.gone=!0;return t.length===0?e:e.filter(e=>p.has(e.key))};n.lanes=n.lanes.map(i),n.one=i(n.one);for(let e of[n.due,n.slow])for(let t of e.keys())p.has(t)||e.delete(t);m(t,n,l.queue===!1&&!l.full[t]?1:o,l,f);for(let[e,n]of s[t].entries())s[t][e]=V(n,0,6,o)}for(let e of t)h(e,a[e.way],o,l,f);t=t.filter(e=>e.light>=0&&!(e.gone&&e.light<.03));for(let e of r)e.t+=o/.45;r=r.filter(e=>e.t<1)},clear(){t=[],r=[],a=[i(),i()],l=0}};return g}let U=e=>({at:e,speed:0});function W(e,t,n,r){let i=e.at-t,a=e.speed+r*i,o=Math.exp(-r*n),s={at:t+(i+a*n)*o,speed:(e.speed-r*a*n)*o};return Math.abs(s.at-t)<.02&&Math.abs(s.speed)<.02?U(t):s}let G=(e,t,n,r)=>t+(e-t)*Math.exp(-n*r),te=(e=performance.now())=>performance.timeOrigin+e,ne=(e,t)=>t===1/0||e.from.at===e.to&&e.from.speed===0?U(e.to):W(e.from,e.to,Math.max(0,t-e.since)/1e3,e.stiffness),K=[32,33],q=[[[14,16,33,5,40,6,36,17,21,23],T(.1)],[[40,6,56,20,50,25,36,17],T(.045)],[[6,42,11,18,21,23,15,40],T(.055)],[[56,20,58,42,51,42,50,25],E(.12)],[[58,42,42,61,38,54,51,42],E(.22)],[[42,61,18,61,22,54,38,54],E(.16)],[[18,61,6,42,15,40,22,54],E(.07)]];function re(e){let t=new Path2D(`M39.1 6.6 51.9 17.4Q55 20 55.5 24L57.5 40Q58 44 55.2 46.8L44.8 57.2Q42 60 38 60H23Q19 60 16.5 56.9L8.5 47.1Q6 44 6.8 40.1L10.2 22.9Q11 19 14.4 16.9L32.6 6.1Q36 4 39.1 6.6Z`),r=[],i=[],a,l=[];function u(e,{stone:t},n){e.save(),e.translate(t.x,t.y),e.scale(t.size/240,t.size/240),n(),e.restore()}function f(t){return r.length===t||(r=d(t).map(([t,n])=>e.filter(e=>e.a>=t&&e.a<=n)),i=r.map(e=>p(e,1))),r}function p(e,t){let n=new Path2D,r=Math.max(2,Math.ceil(e.length*t));for(let t=0;t<r;t++){let r=e[t];r!==void 0&&n.lineTo(r.x,r.y)}return n}function m({stone:e},{stone:n},r){let i=a?.of;if(i?.ratio===r&&i.ink===n&&i.stone.x===e.x&&i.stone.y===e.y&&i.stone.size===e.size)return a;let o=e.size/64*r,s={x:e.x*r,y:e.y*r},c=Math.ceil(K[1]*o)+2,[l,u,d]=[Math.floor(s.x)-c,Math.floor(s.y)-c,2*c+1],f=S(d,d),p=x(f);if(p!==null){p.translate(s.x-l,s.y-u),p.scale(o,o),p.translate(-K[0],-K[1]),p.fillStyle=w(n),p.fill(t),p.clip(t);for(let[e,t]of q){p.beginPath();for(let t=0;t<e.length;t+=2)p.lineTo(e[t]??0,e[t+1]??0);p.closePath(),p.fillStyle=t,p.fill()}return a={picture:f,x:l,y:u,size:d,of:{stone:e,ratio:r,ink:n}},a}}return{step(e,t){for(let[n,r]of f(t.length).entries()){let i=t[n]??0;if(Math.random()>=Math.max(0,i-.55)*60*e)continue;let a=r[Math.floor((r.length-1)*Math.min(1,i))];if(a===void 0)continue;let o=Math.atan2(a.y,a.x)+(Math.random()-.5)*1.3,s=70+120*Math.random();l.push({x:a.x,y:a.y,vx:Math.cos(o)*s,vy:Math.sin(o)*s,t:0,life:.2+.28*Math.random()})}for(let t of l)t.t+=e,t.vy+=90*e,t.x+=t.vx*e,t.y+=t.vy*e;l=l.filter(e=>e.t<e.life&&e.y<120)},draw(e,t,r,{average:i,lanes:a},l){u(e,t,()=>{let n=Math.min(158,Math.min(t.stone.x,t.stone.y)*240/t.stone.size),a=e.createRadialGradient(0,0,60,0,0,n);a.addColorStop(0,w(r.ember,.6*i)),a.addColorStop(1,w(r.ember,0)),e.fillStyle=a,e.beginPath(),e.arc(0,0,n,0,2*Math.PI),e.fill()});let d=m(t,r,l);d!==void 0&&e.drawImage(d.picture,d.x/l,d.y/l,d.size/l,d.size/l),a!==void 0&&u(e,t,()=>{e.scale(t.side,1),e.lineCap=`round`,e.lineWidth=8.5;for(let t of n)for(let n=0;n<5;n++){let i=o(t,n),[l,u]=[s(t),s(t)+c(t)*138];e.beginPath(),e.moveTo(l,i),e.lineTo(u,i),e.strokeStyle=T(.055),e.stroke();let d=a[t]?.[n]??0;if(d<.03)continue;let f=e.createLinearGradient(l,0,u,0);f.addColorStop(0,w(r.inside.ways[t],.85*d)),f.addColorStop(.55,w(r.inside.ways[t],0)),e.strokeStyle=f,e.stroke()}})},drawEdges(e,t,n,r){u(e,t,()=>{e.lineCap=`round`,e.lineJoin=`round`;let a=Math.max(6,720/t.stone.size);for(let[t,o]of f(r.length).entries()){let s=i[t];e.lineWidth=a,e.strokeStyle=w(n.thread),s!==void 0&&e.stroke(s);let c=Math.max(0,Math.min(1,r[t]??0));if(c<.005)continue;let l=C(C(n.thread,n.ember,.55),n.ember,c*1.4),u=p(o,c);c>.5&&(e.lineWidth=a*2.3,e.strokeStyle=w(l,.56*(c-.5)),e.stroke(u)),e.lineWidth=a,e.strokeStyle=w(l),e.stroke(u)}for(let t of l){let r=1-t.t/t.life;e.beginPath(),e.moveTo(t.x,t.y),e.lineTo(t.x-t.vx*.045,t.y-t.vy*.045),e.lineWidth=.6+1.6*r,e.strokeStyle=w(n.ember,r),e.stroke()}})}}}let J=[{lap:2.6,long:74,pace:2.2,alpha:{light:.16,dark:.16},over:2},{lap:1.8,long:52,pace:3.4,alpha:{light:.3,dark:.4},over:0}];function Y(e,t){let n=e===0?-1:1,i=r[e],[a,o]=[i+n*17,i-n*17],s=.93,[c,l]=[Math.cos(s)*93,n*Math.sin(s)*93],u=[c+Math.sin(s)*30,l-n*Math.cos(s)*30,92,a,126,a],d=[104,o,99,n*9,93,n*1.5],f=new Path2D;f.moveTo(c,l),f.bezierCurveTo(...u),f.lineTo(t+8,a),f.lineTo(t+8,o),f.lineTo(126,o),f.bezierCurveTo(...d),f.arc(0,0,93,n*.02,n*s,n<0),f.closePath();let p=new Path2D;return p.moveTo(c,l),p.bezierCurveTo(...u),p.lineTo(t+8,a),p.moveTo(t+8,o),p.lineTo(126,o),p.bezierCurveTo(...d),{shape:f,walls:p}}function ie(){let e;return{draw(t,i,a,o,s){let c=i.tubeEnd;if(e?.end!==c){let t=Array.from({length:Math.floor((c+8)/4)+1},(e,t)=>t*4*2*Math.PI),n=J.map(({long:e})=>({sin:t.map(t=>Math.sin(t/e)),cos:t.map(t=>Math.cos(t/e))}));e={end:c,horns:[Y(0,c),Y(1,c)],waves:n}}let l=i.ball.r/94;t.save(),t.translate(i.ball.x,i.ball.y),t.scale(l*i.side,l);for(let i of n){let{shape:n,walls:u}=e.horns[i],d=a.ways[i],f=r[i];t.fillStyle=w(d,.06),t.fill(n),t.save(),t.clip(n);let p=o[i]<.001?0:Math.max(.05,o[i]),m=f+17-p*2*17,h=p===0?0:Math.min(1,(1-p)*6),g=i===0?Math.max(0,(o[0]-.8)*5)*44:0,_=i===0?-1:1;for(let[n,{lap:r,pace:i,alpha:o,over:l}]of J.entries()){let{sin:u=[],cos:p=[]}=e.waves[n]??{},v=_*s*i,[y,b]=[r*h*Math.cos(v),r*h*Math.sin(v)],x=m-l*h;t.beginPath(),t.moveTo(0,f+60);for(let e=0;e<u.length;e++){let n=e*4,r=g===0?0:g*Math.max(0,1-(n-40)/86)**2;t.lineTo(n,x-r+(u[e]??0)*y+(p[e]??0)*b)}t.lineTo(c+8,f+60),t.fillStyle=w(d,a.dark?o.dark:o.light),t.fill()}t.restore();let v=Math.max(0,(o[i]-.93)/.06999999999999995),y=v>.4?a.warning:a.glass,b=v>.4?.75+.25*Math.sin(s*3.2):.9,x=t.createLinearGradient(40,0,136,0);x.addColorStop(0,w(y,0)),x.addColorStop(.45,w(y,.6*b)),x.addColorStop(1,w(y,b)),t.lineWidth=(1.5+1.2*v)/Math.max(.6,l),t.strokeStyle=x,t.stroke(u),t.fillStyle=T(a.dark?.1:.55),t.fillRect(126,f-17+4,c-126-6,3)}t.restore()}}}let ae=3.2,X={wide:8,narrow:4.5},Z={light:.24,dark:.34},oe=.18;function se(e){let t=new Path2D;for(let{x:n,y:r}of e)t.lineTo(n,r);return{points:e,path:t}}let ce=(e,t)=>e.kind===t.kind&&e.width===t.width,le=e=>{let t=Math.max(0,Math.min(1,e));return t*t*(3-2*t)};function ue(e,t){let n=(e.x+t.x)/2;return Array.from({length:17},(r,i)=>{let a=i/16,o=1-a,[s,c,l,u]=[o*o*o,3*o*o*a,3*o*a*a,a*a*a];return{x:s*e.x+(c+l)*n+u*t.x,y:(s+c)*e.y+(l+u)*t.y}})}function de(e){let t=[0];for(let n=1;n<e.length;n++){let[r,i]=[e[n-1],e[n]];r!==void 0&&i!==void 0&&t.push((t[n-1]??0)+Math.hypot(i.x-r.x,i.y-r.y))}let n=t[t.length-1]??0;return{long:n,far:0,at(r){let i=Math.max(1,t.findIndex(e=>e>=Math.min(r,n))),[a,o]=[e[i-1],e[i]];if(a===void 0||o===void 0)return{x:0,y:0};let[s,c]=[t[i-1]??0,t[i]??0],l=Math.max(0,Math.min(1,(r-s)/Math.max(.01,c-s)));return{x:a.x+(o.x-a.x)*l,y:a.y+(o.y-a.y)*l}}}}function fe(e,{colours:t,edge:r,age:i,drawn:o}){let s=x(e),c=/* @__PURE__ */ new Map,d=/* @__PURE__ */ new Map,g=ee(),_=ie(),v=re(r),y=z(i);g.onBall=y.touch;let b,S,T=[0,0],E=[],D=0,O=0,k=/* @__PURE__ */ new Map,[A,j]=[0,1],[M,N]=[!1,!1],P,F,I=0,L=!1,R=t,B=[/* @__PURE__ */ new Map,/* @__PURE__ */ new Map],V=[/* @__PURE__ */ new Map,/* @__PURE__ */ new Map],H=[/* @__PURE__ */ new Map,/* @__PURE__ */ new Map];function K(e,{list:t,height:n}){let r=k.get(e);if(r===void 0)return{y:n/2,light:0};let i=Math.max(0,ne(r.light,I).at),{at:a}=ne(r.y,I);if(t.content<=t.height+1)return{y:t.top+a,light:i};let o=t.top+a-A,s=t.top+t.height,c=le((o-t.top+4)/26)*le((s+4-o)/26);return{y:Math.max(t.top-6,Math.min(s+6,o)),light:i*c}}function q(e,t){let{x:n,y:r,size:i}=t.stone;return t.kind===`wide`?{x:n+i*.38,y:r+i*(e===0?-.135:.16)}:{x:n+(e===0?X.narrow:-X.narrow),y:r+i*.3}}function J(e,t,n){let r=B[e];if(r.has(t))return r.get(t);let i=b?.trunks.findIndex(e=>e.key===t)??-1,a=n.branches[i]?.node,o=a===void 0?void 0:se(ue(q(e,n),{x:a.x,y:a.y+(e===0?-X.wide:X.wide)}));return r.set(t,o),o}let Y=/* @__PURE__ */ new Map,fe=[];function pe(){Y.clear();let e=/* @__PURE__ */ new Map;for(let{want:t}of d.values())k.get(t.row)?.folded===!1&&e.set(t.branch,[...e.get(t.branch)??[],t]);for(let t of e.values())for(let[e,n]of t.entries()){let r=(e-(t.length-1)/2)*4;Y.set(n.key,Math.max(-12,Math.min(12,r)))}fe=[...d.values()].sort((e,t)=>Number(t.want.behind===!0)-Number(e.want.behind===!0))}function me(e,t,n,r,i){let a=e===0?-1:1;if(n.kind===`narrow`){let t=q(e,n),i=r+a*X.narrow,o=Math.min(16,Math.max(0,i-t.y));return[t,...Array.from({length:7},(e,n)=>{let r=n/6;return{x:t.x+o*r*r,y:i-o*(1-r)*(1-r)}}),{x:n.list.x+2,y:i}]}let o=n.branches[b?.trunks.findIndex(e=>e.key===t.branch)??-1]?.node;return o===void 0?[]:ue({x:o.x,y:o.y+a*X.wide+i},{x:n.list.x+2,y:r+a*X.wide})}function Q(e,t,n){let{y:r}=K(t.row,n),i=Y.get(t.key)??0,a=V[e].get(t.key);if(a?.y===r&&a.off===i)return a;let o={...se(me(e,t,n,r,i)),y:r,off:i};return V[e].set(t.key,o),o}let he={outside(e,t){if(S===void 0)return{long:0,far:0,at:()=>({x:0,y:0})};let n=S,r=150*n.ball.r/94,i=f(n),a=a=>a<r?y.over(n,e,t,Math.max(0,a/r)):u(n,e,Math.min(1,(a-r)/i)),o=r+i;return{long:o,far:r,at:e===0?a:e=>a(o-e)}},house(e,t){let n=d.get(t);if(b===void 0||n===void 0||n.leaving)return;let r=J(e,n.want.branch,b.layout),i=Q(e,n.want,b.layout),a=H[e].get(t);if(a?.trunk===r&&a?.leaf===i)return a.track;let o=[...r?.points??[],...i.points],s=de(e===0?o:o.reverse());return H[e].set(t,{trunk:r,leaf:i,track:s}),s},waiting:(e,t,n)=>S===void 0?{x:0,y:0}:l(S,e,t,n),single:(e,t)=>S===void 0?{x:0,y:0}:p(S,e,t),singleHolds:e=>S===void 0?0:h(S,e),singleTail:e=>S===void 0?0:m(S,e),city:()=>S===void 0?0:y.city(S)};function ge(e){if(b===void 0)return;let t=e===1/0,r=(n,r,i)=>t?U(r):W(n,r,e,i),i=d.size;for(let e of[c,d])for(let[t,n]of e)n.ways=[r(n.ways[0],n.leaving?0:n.want.down,ae),r(n.ways[1],n.leaving?0:n.want.up,ae)],n.light=r(n.light,b.lit===void 0||b.lit.has(t)?1:oe,14),n.leaving&&n.ways[0].at+n.ways[1].at<.1&&e.delete(t);d.size!==i&&pe();let a={milk:b.queue!==!1,late:b.late,lost:b.lost,level:T};if(t)[T[0],T[1]]=b.level,E=[...b.cores],{average:D}=b,y.settle(a),g.clear();else{O+=e;for(let t of n)T[t]=G(T[t],b.level[t],2.4,e);E=b.cores.map((t,n)=>G(E[n]??0,t,2.6,e)),D=G(D,b.average,2.6,e),g.step(e,b,he),v.step(e,E),y.step(e,a)}}function _e(e,{points:t,path:n},r,i,a){a<.005||t.length<2||(e.lineWidth=Math.max(1,r),e.strokeStyle=w(C(R.card,i,a)),e.stroke(n))}function ve(e,t,n,r,i,a=1){_e(e,t,1,R.thread,Math.max(0,1-r)*i),r>.2&&_e(e,t,r,R.ways[n],(R.dark?Z.dark:Z.light)*i*a*Math.min(1,r))}function ye(e,t){e.lineCap=`butt`,e.lineJoin=`round`;let r=(e,t)=>Math.max(0,e.ways[t].at);for(let i of n){for(let[n,a]of c){let o=J(i,n,t);o!==void 0&&ve(e,o,i,r(a,i),a.light.at)}t.kind===`narrow`&&be(e,i,t);for(let n of fe){let{light:a}=K(n.want.row,t);a<.01||ve(e,Q(i,n.want,t),i,r(n,i),a*n.light.at,n.want.behind===!0?.6:1)}}}function be(e,t,n){let r=q(t,n),i=[...d.values()].map(e=>({width:Math.max(0,e.ways[t].at),light:e.light.at,at:K(e.want.row,n)})).filter(e=>e.at.light>.01).sort((e,t)=>e.at.y-t.at.y),a=i.reduce((e,t)=>e+t.width**2,0),{y:o}=r;for(let n of i){let s=Math.max(o,n.at.y-16);_e(e,se([{x:r.x,y:o},{x:r.x,y:s+1}]),Math.min(8,Math.sqrt(a)),a>.04?R.ways[t]:R.thread,a>.04?(R.dark?Z.dark:Z.light)*Math.max(...i.map(e=>e.light)):1),a=Math.max(0,a-n.width**2),o=s}}function xe(e,t,n,r,i){let{x:a,size:o}=i.stone,s=Math.abs(e-a)<o*.375&&Math.abs(t-i.stone.y)<o*.42,c=Math.hypot(e-i.ball.x,t-i.ball.y)<i.ball.r,l=s||c&&y.milk()<.5?R.inside:R;return r?l.small:l.ways[n]}let Se=e=>d.get(e)?.light.at??(b?.lit===void 0?1:oe),Ce=/* @__PURE__ */ new WeakMap;function we(e){let t=Ce.get(e)??{whole:w(e),tail:w(e,.55),end:w(e,0)};return Ce.set(e,t),t}function Te(e,t,n,r){let i=xe(t.x,t.y,t.way,t.small,n),a=d.get(t.key),o=a===void 0||b===void 0||t.state===`wait`||Math.abs(t.x-n.stone.x)<n.stone.size/2?1:(t.way===0?t.state===`out`:t.state===`in`)?K(a.want.row,b.layout).light:1,s=Math.max(0,t.light)*Se(t.key)*o;if(s<.02)return;let c=n.side*(t.x-n.ball.x),l=126*n.ball.r/94,u=(t.small?2.8:4)*r*(c<l?Math.max(.5,1-(l-c)/(2.2*n.ball.r)):1),f=Math.hypot(t.vx,t.vy),{whole:p,tail:m,end:h}=we(i);if(e.globalAlpha=Math.min(1,s),f>60){let n=Math.min(17,f*.06)*r,[i,a]=[t.x-t.vx/f*n,t.y-t.vy/f*n],o=e.createLinearGradient(t.x,t.y,i,a);o.addColorStop(0,m),o.addColorStop(1,h),e.beginPath(),e.moveTo(t.x,t.y),e.lineTo(i,a),e.lineWidth=u*1.7,e.strokeStyle=o,e.stroke()}e.beginPath(),e.arc(t.x,t.y,u,0,2*Math.PI),e.fillStyle=p,e.fill(),t.small&&(e.globalAlpha=Math.min(1,.7*s),e.beginPath(),e.arc(t.x,t.y,u*2.05,0,2*Math.PI),e.lineWidth=1.5*r,e.strokeStyle=p,e.stroke())}function Ee(e,t,n){e.lineWidth=(1.6*(1-t.t)+.4)*n,e.strokeStyle=w(R.inside.ways[t.way],(1-t.t)*Se(t.key));for(let r=0;r<6;r++){let i=r*Math.PI/3+.4,[a,o]=[(2+4*t.t)*n,(4+6*t.t)*n];e.beginPath(),e.moveTo(t.x+Math.cos(i)*a,t.y+Math.sin(i)*a),e.lineTo(t.x+Math.cos(i)*o,t.y+Math.sin(i)*o),e.stroke()}}function $(){if(b===void 0||S===void 0||s===null)return;let{layout:t}=b,n=s,[r,i]=[Math.round(t.width*j),Math.round(t.height*j)];(e.width!==r||e.height!==i)&&(e.width=r,e.height=i),n.setTransform(j,0,0,j,0,0),n.clearRect(0,0,t.width,t.height),ye(n,t),y.draw(n,S,R,j),y.drawFront(n,S,R),_.draw(n,S,R,T,O);let a=b.queue===!0?g.turns:void 0;v.draw(n,S,R,{cores:E,average:D,lanes:a},j);let c=Math.max(.6,Math.min(1,t.stone.size/200));for(let e of g.drops)Te(n,e,S,c);n.globalAlpha=1;for(let e of g.bursts)Ee(n,e,c);v.drawEdges(n,S,R,E),L||(L=!0,o())}function De(e){let t=F===void 0?0:Math.min(.05,(e-F)/1e3);F=e,I=te(e),ge(t),$(),P=requestAnimationFrame(De)}function Oe(){N||!M||b===void 0?(P!==void 0&&cancelAnimationFrame(P),P=void 0):P===void 0&&(F=void 0,P=requestAnimationFrame(De)),N&&(I=1/0,ge(1/0),$())}function ke(e){let t=b;b=e,(S===void 0||t?.layout!==e.layout)&&(S=a(e.layout));let n=(e,t)=>{let n=new Map(e);e.clear();for(let r of t){let t=n.get(r.key);e.set(r.key,t===void 0?{want:r,ways:[U(0),U(0)],light:U(1),leaving:!1}:Object.assign(t,{want:r,leaving:!1}))}for(let[t,r]of n)e.has(t)||e.set(t,Object.assign(r,{leaving:!0}))};n(c,e.trunks),n(d,e.leaves);for(let e of[...B,...V,...H])e.clear();pe(),t!==void 0&&!ce(t.layout,e.layout)&&g.clear()}return{tell(e){switch(e.kind){case`scene`:({rows:k,scrolled:A,ratio:j}=e),ke(e.scene),Oe();return;case`scroll`:A=e.top,N&&$();return;case`look`:y.lookAt(e.x,e.y);return;case`colours`:({colours:R}=e),N&&$();return;case`run`:({running:M,still:N}=e),Oe()}},stop(){P!==void 0&&cancelAnimationFrame(P),P=void 0,y.stop()}}}function pe(){if(typeof requestAnimationFrame!=`function`)return!1;let e=new OffscreenCanvas(1,1).getContext(`webgl`);return e?.getExtension(`WEBGL_lose_context`)?.loseContext(),e!==null}let me=e=>{postMessage(e)},Q;addEventListener(`message`,({data:e})=>{e.kind===`begin`?pe()?Q=fe(e.canvas,{...e,drawn:()=>{me(`drawn`)}}):me(`cannot`):Q?.tell(e)})})();