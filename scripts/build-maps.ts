// Builds the region outlines the Map page draws and the server places stations with: web/public/maps/*.json.
//
//   tsx scripts/build-maps.ts [download folder]
//
// Sources (downloaded once into the folder, default a temporary one; the output is committed, so this only runs when
// the outlines should change):
// - DXCC entities: Natural Earth 10m admin-0 map subunits (public domain), each subunit given its entity below, and
//   islands that are entities of their own split off by where they lie. Entities too small for the map (reefs,
//   atolls) have no outline: the page marks them with a dot at the cty country file's position.
// - US states and Canadian provinces and territories: Natural Earth 50m admin-1 (public domain). DC is drawn as part
//   of Maryland, as ARRL counts it for WAS.
// - CQ and ITU zones: github.com/HB9HIL/hamradio-zones-geojson (MIT, Copyright (c) 2024 HB9HIL), as Wavelog uses.
//   Their outlines carry on past 180 degrees rather than being cut at the date line.
//
// Each outline is simplified (Ramer-Douglas-Peucker, 0.03 degrees) and rounded to 0.01 degree: a ring is a flat list
// of whole hundredths of a degree, lon, lat, lon, lat... Rings a region has are listed together (holes too), so a
// point is inside when it is inside an odd number of them.
import { mkdirSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Cty } from '../src/features/dxcc.ts';

const NE = 'https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson';
const ZONES = 'https://raw.githubusercontent.com/HB9HIL/hamradio-zones-geojson/main';
const SOURCES = {
  subunits: `${NE}/ne_10m_admin_0_map_subunits.geojson`,
  admin1: `${NE}/ne_50m_admin_1_states_provinces.geojson`,
  cq: `${ZONES}/cqzones.geojson`,
  itu: `${ZONES}/ituzones.geojson`,
  cty: 'https://www.country-files.com/cty/cty.csv',
};
const TOL = 0.03;
/** Rings smaller than this (square degrees) are dropped, unless they are a region's largest. */
const MIN_AREA = 0.002;

type Pt = [number, number];
type Ring = Pt[];
interface Feature { properties: Record<string, unknown>; geometry: { type: string; coordinates: unknown } | null }

const dir = process.argv[2] ?? join(tmpdir(), 'w1giv-map-sources');
mkdirSync(dir, { recursive: true });
async function download(name: keyof typeof SOURCES): Promise<string> {
  const file = join(dir, name === 'cty' ? 'cty.csv' : `${name}.geojson`);
  if (!existsSync(file)) {
    const r = await fetch(SOURCES[name]);
    if (!r.ok) throw new Error(`${SOURCES[name]}: HTTP ${r.status}`);
    writeFileSync(file, Buffer.from(await r.arrayBuffer()));
  }
  return readFileSync(file, 'utf8');
}
const source = async (name: Exclude<keyof typeof SOURCES, 'cty'>) => (JSON.parse(await download(name)) as { features: Feature[] }).features;

/** Each polygon of a feature: its outer ring first, then its holes. */
function polygons(f: Feature): Ring[][] {
  const g = f.geometry;
  if (!g) return [];
  if (g.type === 'Polygon') return [g.coordinates as Ring[]];
  if (g.type === 'MultiPolygon') return g.coordinates as Ring[][];
  return [];
}
const area = (r: Ring) => { let a = 0; for (let i = 0, j = r.length - 1; i < r.length; j = i++) a += (r[j]![0] - r[i]![0]) * (r[j]![1] + r[i]![1]); return Math.abs(a / 2); };
function centre(r: Ring): Pt { let x = 0, y = 0; for (const p of r) { x += p[0]; y += p[1]; } return [x / r.length, y / r.length]; }

function rdp(pts: Ring, tol: number): Ring {
  if (pts.length < 3) return pts;
  const keep = new Uint8Array(pts.length); keep[0] = 1; keep[pts.length - 1] = 1;
  const stack: [number, number][] = [[0, pts.length - 1]];
  while (stack.length) {
    const [a, b] = stack.pop()!;
    const [ax, ay] = pts[a]!, [bx, by] = pts[b]!, dx = bx - ax, dy = by - ay, len = Math.hypot(dx, dy);
    let best = -1, far = 0;
    for (let i = a + 1; i < b; i++) {
      const [px, py] = pts[i]!;
      const d = len === 0 ? Math.hypot(px - ax, py - ay) : Math.abs(dy * px - dx * py + bx * ay - by * ax) / len;
      if (d > far) { far = d; best = i; }
    }
    if (far > tol && best > 0) { keep[best] = 1; stack.push([a, best], [best, b]); }
  }
  return pts.filter((_, i) => keep[i]);
}
/** A closed ring simplified: split in two at its farthest point so both ends are kept. */
function simplify(r: Ring): Ring {
  const open = r.length > 1 && r[0]![0] === r[r.length - 1]![0] && r[0]![1] === r[r.length - 1]![1] ? r.slice(0, -1) : r;
  if (open.length < 4) return open;
  let far = 0, k = 0;
  for (let i = 1; i < open.length; i++) { const d = Math.hypot(open[i]![0] - open[0]![0], open[i]![1] - open[0]![1]); if (d > far) { far = d; k = i; } }
  const out = [...rdp(open.slice(0, k + 1), TOL).slice(0, -1), ...rdp([...open.slice(k), open[0]!], TOL).slice(0, -1)];
  return out;
}
const pack = (r: Ring) => r.flatMap(([x, y]) => [Math.round(x * 100), Math.round(y * 100)]);

/** Region id to its polygons (outer ring and holes each). */
type Regions = Map<string, Ring[][]>;
function add(m: Regions, id: string, polys: Ring[][]) { m.set(id, [...(m.get(id) ?? []), ...polys]); }
function write(name: string, m: Regions, extra: Record<string, unknown> = {}) {
  const regions: Record<string, number[][]> = {};
  const labels: Record<string, [number, number]> = {};
  for (const [id, polys] of [...m].sort(([a], [b]) => a.localeCompare(b, 'en', { numeric: true }))) {
    const biggest = Math.max(...polys.map((p) => area(p[0]!)));
    const rings: number[][] = [];
    for (const p of polys) {
      const outer = area(p[0]!);
      if (outer < MIN_AREA && outer < biggest) continue;
      for (const ring of p) {
        const s = simplify(ring);
        if (s.length >= 3) rings.push(pack(s));
        else if (ring === p[0]) { // a tiny island that simplifies away: its own four corners
          const xs = ring.map((q) => q[0]), ys = ring.map((q) => q[1]);
          rings.push(pack([[Math.min(...xs), Math.min(...ys)], [Math.max(...xs), Math.min(...ys)], [Math.max(...xs), Math.max(...ys)], [Math.min(...xs), Math.max(...ys)]]));
        }
      }
      if (outer === biggest) { const c = centre(p[0]!); labels[id] = [Math.round(c[0] * 100) / 100, Math.round(c[1] * 100) / 100]; }
    }
    regions[id] = rings;
  }
  const out = join('web/public/maps', `${name}.json`);
  mkdirSync('web/public/maps', { recursive: true });
  writeFileSync(out, JSON.stringify({ ...extra, labels: { ...labels, ...(extra.labels as object ?? {}) }, regions }));
  console.log(`${out}: ${Object.keys(regions).length} regions, ${(readFileSync(out).length / 1024).toFixed(0)} KB`);
}

// ── DXCC ─────────────────────────────────────────────────────────────────────────────────────────────────────────
// Natural Earth subunit (by its SU_A3 code, else its admin-0 name) to DXCC entity number, checked by hand
// against cty.csv's entity list. A function picks per polygon, by the polygon's centre, for subunits holding
// islands that are entities of their own. null: left off the map (disputed ground no entity covers).
type Pick = number | null | ((lon: number, lat: number) => number | null);
const box = (lon: number, lat: number, w: number, s: number, e: number, n: number) => lon >= w && lon <= e && lat >= s && lat <= n;
const BY_SUBUNIT: Record<string, Pick> = {
  RUE: (lon, lat) => (lat > 79.5 && lon > 44 && lon < 66 ? 61 : 54), // European Russia; Franz Josef Land
  RUA: 15, RUK: 126, RUC: 288, // Asiatic Russia, Kaliningrad; Crimea counts as Ukraine
  MYS: (lon) => (lon < 105 ? 299 : 46), // West and East Malaysia
  KIR: (lon) => (lon > 169 && lon < 170.5 ? 490 : lon > 170 ? 301 : lon < -165 ? 31 : 48), // Banaba, Western, Central, Eastern Kiribati
  COK: (_lon, lat) => (lat > -12 ? 191 : 234), // North and South Cook
  FSA: (lon) => (lon < 60 ? 41 : lon < 74 ? 131 : 10), // Crozet, Kerguelen, Amsterdam & St Paul
  JUI: 124, EUI: 124, BSI: 124, // Juan de Nova & Europa (Bassas da India with them)
  GRC: (lon, lat) => (box(lon, lat, 23.3, 34.7, 26.4, 35.8) ? 40 : lat < 37.55 && lon > 26.25 ? 45 : 236), // Crete, Dodecanese, Greece
  BRA: (lon, lat) => (box(lon, lat, -33, -4.5, -32, -3.5) ? 56 : box(lon, lat, -30, -21, -28.5, -20) ? 273 : box(lon, lat, -29.6, 0.6, -29, 1.2) ? 253 : 108),
  COL: (lon, lat) => (lon < -78 && lat > 11 ? 216 : box(lon, lat, -82, 3.8, -81.4, 4.2) ? 161 : 116), // San Andres, Malpelo
  MEX: (lon, lat) => (lon < -110 && lat > 18 && lat < 19.8 ? 204 : 50), // Revillagigedo
  CHX: 112, // Chile (its islands are under CHS)
  CAN: (lon, lat) => (box(lon, lat, -60.3, 43.8, -59.6, 44.1) ? 211 : 1), // Sable (St Paul Island is not in the data: a dot)
  AUZ: (lon, lat) => (box(lon, lat, 158.9, -31.9, 159.4, -31.3) ? 147 : 150), // Lord Howe
  CSI: null, // Coral Sea reefs that are no entity (Willis Island and Mellish Reef are not in the data: dots)
  FJI: (_lon, lat) => (lat > -13 ? 460 : box(_lon, lat, 174, -23, 175, -21.5) ? 489 : 176), // Rotuma, Conway Reef, Fiji
  SLB: (lon) => (lon > 165.4 ? 507 : 185), // Temotu, Solomon Islands
  PYF: (lon, lat) => (lat > -11 ? 509 : lat < -21.5 && lon < -143 ? 508 : 175), // Marquesas, Austral, French Polynesia
  PCN: (lon) => (lon > -125.5 ? 513 : 172), // Ducie, Pitcairn
  MUS: (lon, lat) => (lon > 63 ? 207 : lat > -17.5 ? 4 : 165), // Rodriguez, Agalega & St Brandon, Mauritius
  NLY: (lon) => (lon < -67 ? 520 : 519), // Bonaire; Saba & St Eustatius
  ATB: (lon, lat) => (lat > -63.5 && lon > -63 && lon < -53 ? 241 : 13), // South Shetland, Antarctica
  ATP: 199, // Peter 1
  REU: 453, // Reunion
  JPB: 192, JPV: 192, // Bonin and Volcano Islands: Ogasawara
  INA: 11, INN: 11, INL: 142, // Andaman & Nicobar, Lakshadweep
  GNA: 195, // Annobon
  NZA: 16, TKL: 270, // NZ Subantarctic, Tokelau
  BVT: 24, // Bouvet
  PMD: 256, // Madeira
  BAC: 205, SHT: 274, // Ascension, Tristan da Cunha
  ZAI: 201, // Prince Edward & Marion
  SEC: 32, SEM: 32, // Ceuta & Melilla
  // Natural Earth files Chile's islands under Sala y Gomez: San Felix, Juan Fernandez, and Sala y Gomez with Easter Island
  CHS: (lon, lat) => (box(lon, lat, -80.4, -26.6, -79.8, -26.1) ? 217 : box(lon, lat, -81, -34, -78.7, -33.4) ? 125 : lon < -100 ? 47 : null),
  ESB: 283, WSB: 283, // UK Base Areas on Cyprus
  SOL: 232, KNX: 137, KNZ: 344, COD: 414, DEU: 230, TUR: 390, CIV: 428, SRV: 296, TLP: 511,
  BHF: 501, BIS: 501, BHB: 501, USG: 105, BRI: 108, PRK: 344, VAT: 295, CYN: 215, CNM: 215,
  KAS: null, KAB: 130, SPI: null, BRT: null, BJN: null, SER: null,
  CUW: 517, VCT: 98, JQI: 123, VIR: 285, HMD: 111, TZZ: 470, STS: 219, STA: 219, ALD: 5,
  IOD: 33, IOT: 33, KOJ: 137, KOU: 137, KOB: 137, KOD: 137, FSM: 173, SGG: 235, MNP: 166,
  DQI: 197, LQI: 197, KQI: 197, FQI: 20, HQI: 20, WQI: 297, ATC: 150,
  SDS: 521, CZE: 503, KOS: 522, SVK: 504, TLX: 511, BRN: 345, SWZ: 468, GMB: 422, HKG: 321, KOX: 137, KXI: 137,
  BHS: 60, WLF: 298, MAC: 152,
};
/** Admin-0 names Natural Earth spells otherwise than cty.csv, for subunits with no rule above. */
const BY_NAME: Record<string, number> = {};

async function dxcc() {
  const fs = await source('subunits');
  // cty's names, to give every other subunit its entity by name (checked by hand when this was written, 2026-12-12)
  const names = new Cty(await download('cty')).entities.filter((e) => !e.wae);
  const norm = (s: string) => s.toLowerCase().replace(/&/g, 'and').replace(/saint/g, 'st').replace(/st\./g, 'st').replace(/islands/g, 'is').replace(/island/g, 'is').replace(/[^a-z]/g, '');
  const byName = new Map<string, number>();
  for (const e of names) if (!byName.has(norm(e.name))) byName.set(norm(e.name), e.dxcc);
  const m: Regions = new Map(), missing: string[] = [];
  for (const f of fs) {
    const p = f.properties as Record<string, string>;
    const pick: Pick | undefined = p.SU_A3! in BY_SUBUNIT ? BY_SUBUNIT[p.SU_A3!] : BY_NAME[p.ADMIN!] ?? byName.get(norm(p.SUBUNIT!)) ?? byName.get(norm(p.ADMIN!));
    if (pick === undefined) { missing.push(`${p.ADMIN}/${p.SUBUNIT}/${p.SU_A3}`); continue; }
    for (const poly of polygons(f)) {
      const [lon, lat] = centre(poly[0]!);
      const id = typeof pick === 'function' ? pick(lon, lat) : pick;
      if (id !== null) add(m, String(id), [poly]);
    }
  }
  if (missing.length) throw new Error(`subunits with no entity: ${missing.join(', ')}`);
  write('dxcc', m, { source: 'Natural Earth 10m admin-0 map subunits (public domain), split into DXCC entities' });
}

async function states() {
  const fs = await source('admin1');
  const m: Regions = new Map();
  for (const f of fs) {
    const p = f.properties as Record<string, string>;
    if (p.adm0_a3 !== 'USA' && p.adm0_a3 !== 'CAN') continue;
    const id = p.iso_3166_2 === 'US-DC' ? 'US-MD' : p.iso_3166_2!;
    add(m, id, polygons(f));
  }
  write('states', m, { source: 'Natural Earth 50m admin-1 (public domain); DC drawn with Maryland' });
}

async function zones(kind: 'cq' | 'itu') {
  const fs = await source(kind);
  const m: Regions = new Map(), labels: Record<string, [number, number]> = {};
  for (const f of fs) {
    const p = f.properties as Record<string, unknown>;
    const id = String(p[`${kind}_zone_number`]);
    add(m, id, polygons(f));
    const loc = p[`${kind}_zone_name_loc`] as [number, number] | undefined;
    if (loc) labels[id] = [loc[1], loc[0]];
  }
  write(kind, m, { source: 'github.com/HB9HIL/hamradio-zones-geojson (MIT, Copyright (c) 2024 HB9HIL)', labels });
}

await dxcc();
await states();
await zones('cq');
await zones('itu');
