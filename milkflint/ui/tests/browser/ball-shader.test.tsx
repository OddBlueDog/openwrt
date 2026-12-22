// The traffic map's ball draws with a shader on a graphics chip, and a
// plainer way in this browser, which has none: so the shader is put through
// its paces here by itself. It compiles, and draws a ball: solid inside,
// nothing in the corners, milk lighter than glass, no seam where the ball
// ends and the light round it starts; and it goes on through a full turn
// without a leap.
import { expect, test } from 'vitest';
import { BALL_SHADER } from '@/features/dashboard/traffic-map/ball-shader';

const SIZE = 96;

/** The shader ready to draw: the whole picture, with its uniforms as given. */
function shader(): { draw: (over: Record<string, number>) => Uint8Array; stop: () => void } {
  const canvas = document.createElement('canvas');
  canvas.width = SIZE;
  canvas.height = SIZE;
  const g = canvas.getContext('webgl', { preserveDrawingBuffer: true });
  if (g === null) throw new Error('no WebGL in this browser');
  const program = g.createProgram();
  for (const [kind, text] of [
    [g.VERTEX_SHADER, 'attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }'],
    [g.FRAGMENT_SHADER, BALL_SHADER],
  ] as const) {
    const part = g.createShader(kind);
    if (part === null) throw new Error('no shader');
    g.shaderSource(part, text);
    g.compileShader(part);
    expect(g.getShaderInfoLog(part)?.replaceAll('\0', '')).toBe('');
    g.attachShader(program, part);
  }
  g.linkProgram(program);
  expect(g.getProgramParameter(program, g.LINK_STATUS)).toBe(true);
  g.useProgram(program);
  g.bindBuffer(g.ARRAY_BUFFER, g.createBuffer());
  g.bufferData(g.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), g.STATIC_DRAW);
  g.enableVertexAttribArray(0);
  g.vertexAttribPointer(g.getAttribLocation(program, 'at'), 2, g.FLOAT, false, 0, 0);
  g.uniform1f(g.getUniformLocation(program, 'px'), SIZE / 2 / 1.36);
  g.uniform2f(g.getUniformLocation(program, 'mid'), SIZE / 2, SIZE / 2);
  g.uniform4fv(g.getUniformLocation(program, 'hits'), new Float32Array(40).fill(1));
  return {
    draw(over) {
      for (const [name, v] of Object.entries({ time: 3, clock: 3, boil: 3, flow: 0.5, tilt: 0.42, side: 1, ...over }))
        g.uniform1f(g.getUniformLocation(program, name), v);
      g.drawArrays(g.TRIANGLES, 0, 3);
      expect(g.getError()).toBe(g.NO_ERROR);
      const px = new Uint8Array(4 * SIZE * SIZE);
      g.readPixels(0, 0, SIZE, SIZE, g.RGBA, g.UNSIGNED_BYTE, px);
      return px;
    },
    stop() {
      g.getExtension('WEBGL_lose_context')?.loseContext();
    },
  };
}

/** Red, green, blue and how solid: well inside the ball, past its core's light, and in a corner. */
function draw(milk: number): { inside: number[]; corner: number[] } {
  const s = shader();
  const px = s.draw({ milk, spin: 1 });
  s.stop();
  const at = (x: number, y: number): number[] => [...px.slice(4 * (Math.floor(y) * SIZE + Math.floor(x))).slice(0, 4)];
  return { inside: at(SIZE * 0.72, SIZE * 0.42), corner: at(1, 1) };
}

test('the ball’s shader compiles, and draws a ball: milk, or glass', () => {
  const [milk, glass] = [draw(1), draw(0)];
  for (const { inside, corner } of [milk, glass]) {
    expect(inside[3]).toBeGreaterThan(240);
    expect(corner[3]).toBeLessThan(20);
  }
  const light = ([r = 0, g = 0, b = 0]: number[]): number => r + g + b;
  expect(light(milk.inside)).toBeGreaterThan(light(glass.inside) + 150);
});

test('a full turn, of the ball or of anything in it, ends where the next one starts', () => {
  const s = shader();
  const TURN = 2 * Math.PI;
  const apart = (a: Uint8Array, b: Uint8Array): number => a.reduce((n, v, i) => n + Math.abs(v - (b[i] ?? 0)), 0) / a.length;
  for (const milk of [0, 1])
    for (const what of ['spin', 'stir', 'core', 'inner']) {
      const before = s.draw({ milk, [what]: TURN - 0.0001 });
      expect(apart(before, s.draw({ milk, [what]: 0 })), `${what}, milk ${String(milk)}`).toBeLessThan(0.15);
    }
  // (what each turns does show: half a turn on is another picture)
  expect(apart(s.draw({ milk: 1, stir: 0 }), s.draw({ milk: 1, stir: Math.PI }))).toBeGreaterThan(1);
  s.stop();
});

test('from the ball to the light round it there’s no seam, and past that light nothing', () => {
  const s = shader();
  for (const milk of [0, 0.5, 1]) {
    const px = s.draw({ milk, spin: 1 });
    // from its middle to the right, how solid each pixel is; its edge is at 1 / 1.36 of the half
    const solid = Array.from({ length: SIZE / 2 }, (_, i) => px[4 * ((SIZE / 2) * SIZE + SIZE / 2 + i) + 3] ?? 0);
    const edge = SIZE / 2 / 1.36;
    expect(
      solid.slice(0, Math.floor(edge) - 2).every((a) => a === 255),
      `inside, milk ${String(milk)}`,
    ).toBe(true);
    // each fainter than the one before it, give or take the flares, with no gap between the two
    const out = solid.slice(Math.floor(edge) - 2);
    expect(out[4], `just outside, milk ${String(milk)}`).toBeGreaterThan(5);
    expect(out.every((a, i) => i === 0 || a <= (out[i - 1] ?? 0) + 12)).toBe(true);
    // (a corner is 1.41 from the middle, in halves: further than its light goes)
    expect(px.slice(0, 4)).toEqual(new Uint8Array(4));
  }
  s.stop();
});
