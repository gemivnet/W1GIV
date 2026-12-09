// Maidenhead locator math shared by features (satellite passes, spot paths, distances).

/** Centre of a 4, 6, 8 or 10 character Maidenhead square, in degrees. Null if the locator is malformed. */
export function gridToLatLon(grid: string): { lat: number; lon: number } | null {
  const g = grid.trim().toUpperCase();
  if (!/^[A-R]{2}[0-9]{2}([A-X]{2}([0-9]{2}([A-X]{2})?)?)?$/.test(g)) return null;
  let lon = (g.charCodeAt(0) - 65) * 20 - 180 + Number(g[2]) * 2;
  let lat = (g.charCodeAt(1) - 65) * 10 - 90 + Number(g[3]);
  let w = 2, h = 1;
  if (g.length >= 6) { w = 2 / 24; h = 1 / 24; lon += (g.charCodeAt(4) - 65) * w; lat += (g.charCodeAt(5) - 65) * h; }
  if (g.length >= 8) { w /= 10; h /= 10; lon += Number(g[6]) * w; lat += Number(g[7]) * h; }
  if (g.length === 10) { w /= 24; h /= 24; lon += (g.charCodeAt(8) - 65) * w; lat += (g.charCodeAt(9) - 65) * h; }
  return { lat: lat + h / 2, lon: lon + w / 2 };
}

/** Great-circle distance (km) and initial bearing (degrees) from a to b. */
export function pathTo(a: { lat: number; lon: number }, b: { lat: number; lon: number }): { km: number; bearing: number } {
  const r = Math.PI / 180;
  const [f1, f2, dl] = [a.lat * r, b.lat * r, (b.lon - a.lon) * r];
  const c = Math.sin(f1) * Math.sin(f2) + Math.cos(f1) * Math.cos(f2) * Math.cos(dl);
  const km = 6371 * Math.acos(Math.min(1, Math.max(-1, c)));
  const y = Math.sin(dl) * Math.cos(f2), x = Math.cos(f1) * Math.sin(f2) - Math.sin(f1) * Math.cos(f2) * Math.cos(dl);
  return { km, bearing: (Math.atan2(y, x) / r + 360) % 360 };
}
