//! Maidenhead locator math for the browser (web/src/geo.ts; the server's copy is src/geo.ts).
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}
pub fn grid_to_lat_lon(grid: &str) -> Option<LatLon> {
    let g: Vec<char> = grid.trim().to_uppercase().chars().collect();
    let ok = |i: usize, lo: char, hi: char| g.get(i).map_or(false, |c| *c >= lo && *c <= hi);
    let valid = matches!(g.len(), 4 | 6 | 8)
        && ok(0, 'A', 'R')
        && ok(1, 'A', 'R')
        && ok(2, '0', '9')
        && ok(3, '0', '9')
        && (g.len() < 6 || (ok(4, 'A', 'X') && ok(5, 'A', 'X')))
        && (g.len() < 8 || (ok(6, '0', '9') && ok(7, '0', '9')));
    if !valid {
        return None;
    }
    let d = |i: usize| g[i].to_digit(10).unwrap() as f64;
    let c = |i: usize| (g[i] as u32 - 65) as f64;
    let mut lon = c(0) * 20.0 - 180.0 + d(2) * 2.0;
    let mut lat = c(1) * 10.0 - 90.0 + d(3);
    let (mut w, mut h) = (2.0, 1.0);
    if g.len() >= 6 {
        w = 2.0 / 24.0;
        h = 1.0 / 24.0;
        lon += c(4) * w;
        lat += c(5) * h;
    }
    if g.len() == 8 {
        w /= 10.0;
        h /= 10.0;
        lon += d(6) * w;
        lat += d(7) * h;
    }
    Some(LatLon {
        lat: lat + h / 2.0,
        lon: lon + w / 2.0,
    })
}
pub fn path_to(a: &LatLon, b: &LatLon) -> (f64, f64) {
    let r = std::f64::consts::PI / 180.0;
    let (f1, f2, dl) = (a.lat * r, b.lat * r, (b.lon - a.lon) * r);
    let c = f1.sin() * f2.sin() + f1.cos() * f2.cos() * dl.cos();
    let km = 6371.0 * c.clamp(-1.0, 1.0).acos();
    let y = dl.sin() * f2.cos();
    let x = f1.cos() * f2.sin() - f1.sin() * f2.cos() * dl.cos();
    (km, (y.atan2(x) / r + 360.0) % 360.0)
}
const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
/// "770 mi NE" from my grid to theirs; empty when either is missing or malformed.
pub fn grid_path(mine: &str, theirs: &str) -> String {
    let (Some(a), Some(b)) = (grid_to_lat_lon(mine), grid_to_lat_lon(theirs)) else {
        return String::new();
    };
    let (km, bearing) = path_to(&a, &b);
    format!(
        "{} {}",
        miles(km),
        POINTS[((bearing / 45.0).round() as usize) % 8]
    )
}
/// Kilometres as miles for display: "1,240 mi".
pub fn miles(km: f64) -> String {
    format!("{} mi", crate::util::n((km * 0.621371).round() as i64))
}
