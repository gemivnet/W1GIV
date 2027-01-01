/**
 * Writes which US states and Canadian provinces each 4 character grid square lies in, from web/public/maps/states.json:
 * `rust/crates/core/src/squares.txt` and the same text as `src/squares.ts`. A station on the air away from its callbook
 * address is shown by these. A square goes by its south west corner: latitude, longitude. At most two a square, each with a quarter or more of the square's land.
 */
import { readFileSync, writeFileSync } from 'node:fs';

type Ring = [number, number][];
const regions = (JSON.parse(readFileSync('web/public/maps/states.json', 'utf8')) as { regions: Record<string, number[][]> }).regions;
// each ring is lon, lat, lon, lat... in hundredths of a degree
const shapes = Object.entries(regions).map(([id, flat]) => {
  const rs: Ring[] = flat.map((f) => f.flatMap((v, i) => i % 2 ? [] : [[v / 100, f[i + 1]! / 100] as [number, number]]));
  const xs = rs.flat().map((p) => p[0]), ys = rs.flat().map((p) => p[1]);
  const box = [xs, ys].map((v) => [v.reduce((a, b) => Math.min(a, b)), v.reduce((a, b) => Math.max(a, b))]);
  return { id, rs, box };
});
const inside = (rs: Ring[], x: number, y: number) => {
  let on = false;
  for (const r of rs) for (let i = 0, j = r.length - 1; i < r.length; j = i++) {
    const [ax, ay] = r[i]!, [bx, by] = r[j]!;
    if ((ay > y) !== (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax) on = !on;
  }
  return on;
};
const N = 12, out: string[] = [];
for (let lon = -180; lon < -50; lon += 2) for (let lat = 18; lat < 84; lat++) {
  const near = shapes.filter((s) => s.box[0]![0]! < lon + 2 && s.box[0]![1]! > lon && s.box[1]![0]! < lat + 1 && s.box[1]![1]! > lat);
  const n = new Map<string, number>();
  for (let i = 0; near.length && i < N * N; i++) {
    const x = lon + (i % N + 0.5) * 2 / N, y = lat + (Math.floor(i / N) + 0.5) / N;
    const s = near.find((k) => inside(k.rs, x, y));
    if (s) n.set(s.id, (n.get(s.id) ?? 0) + 1);
  }
  const land = [...n.values()].reduce((a, b) => a + b, 0);
  const top = [...n].filter(([, c]) => c >= land / 4).sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).slice(0, 2).map(([id]) => id);
  if (!top.length) continue;
  out.push(`${lat},${lon} ${top.join(' ')}`);
}
const text = `${out.join('\n')}\n`;
writeFileSync('rust/crates/core/src/squares.txt', text);
writeFileSync('src/squares.ts', `/** Written by scripts/build-squares.ts: the states and provinces of each grid square. */\nexport const SQUARES = \`${text}\`;\n`);
console.log(out.length);
