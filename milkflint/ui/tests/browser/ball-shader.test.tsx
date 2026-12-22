// The traffic map's ball draws with a shader on a graphics chip, and a
// plainer way in this browser, which has none: so the shader is put through
// its paces here by itself. It compiles, and draws a ball: solid inside,
// nothing in the corners, milk lighter than glass.
import { expect, test } from 'vitest';
import { BALL_SHADER } from '@/features/dashboard/traffic-map/ball-shader';

const SIZE = 96;

/** Red, green, blue and how solid: well inside the ball, past its core's light, and in a corner. */
function draw(milk: number): { inside: number[]; corner: number[] } {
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
    const shader = g.createShader(kind);
    if (shader === null) throw new Error('no shader');
    g.shaderSource(shader, text);
    g.compileShader(shader);
    expect(g.getShaderInfoLog(shader)?.replaceAll('\0', '')).toBe('');
    g.attachShader(program, shader);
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
  for (const [name, v] of Object.entries({ time: 3, clock: 3, flow: 0.5, tilt: 0.42, spin: 1, side: 1, milk }))
    g.uniform1f(g.getUniformLocation(program, name), v);
  g.uniform4fv(g.getUniformLocation(program, 'hits'), new Float32Array(40).fill(1));
  g.drawArrays(g.TRIANGLES, 0, 3);
  expect(g.getError()).toBe(g.NO_ERROR);
  const at = (x: number, y: number): number[] => {
    const px = new Uint8Array(4);
    g.readPixels(x, y, 1, 1, g.RGBA, g.UNSIGNED_BYTE, px);
    return [...px];
  };
  const seen = { inside: at(SIZE * 0.72, SIZE * 0.42), corner: at(1, 1) };
  g.getExtension('WEBGL_lose_context')?.loseContext();
  return seen;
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
