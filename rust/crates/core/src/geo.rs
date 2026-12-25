//! Maidenhead locator math shared by features (satellite passes, spot paths, distances).

use serde::Serialize;

/// A position in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

/// Distance and initial bearing between two points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Path {
    pub km: f64,
    pub bearing: f64,
}

/// Centre of a 4, 6, 8 or 10 character Maidenhead square, in degrees. None if the locator is malformed.
pub fn grid_to_lat_lon(grid: &str) -> Option<LatLon> {
    let g: Vec<u8> = crate::jsutil::trim(grid).to_uppercase().into_bytes();
    let n = g.len();
    if !matches!(n, 4 | 6 | 8 | 10) {
        return None;
    }
    let field = |i: usize| (b'A'..=b'R').contains(&g[i]);
    let digit = |i: usize| g[i].is_ascii_digit();
    let sub = |i: usize| (b'A'..=b'X').contains(&g[i]);
    if !(field(0) && field(1) && digit(2) && digit(3)) {
        return None;
    }
    if n >= 6 && !(sub(4) && sub(5))
        || n >= 8 && !(digit(6) && digit(7))
        || n == 10 && !(sub(8) && sub(9))
    {
        return None;
    }
    let d = |i: usize| (g[i] - b'0') as f64;
    let l = |i: usize| (g[i] - b'A') as f64;
    let mut lon = l(0) * 20.0 - 180.0 + d(2) * 2.0;
    let mut lat = l(1) * 10.0 - 90.0 + d(3);
    let (mut w, mut h) = (2.0, 1.0);
    if n >= 6 {
        w = 2.0 / 24.0;
        h = 1.0 / 24.0;
        lon += l(4) * w;
        lat += l(5) * h;
    }
    if n >= 8 {
        w /= 10.0;
        h /= 10.0;
        lon += d(6) * w;
        lat += d(7) * h;
    }
    if n == 10 {
        w /= 24.0;
        h /= 24.0;
        lon += l(8) * w;
        lat += l(9) * h;
    }
    Some(LatLon {
        lat: lat + h / 2.0,
        lon: lon + w / 2.0,
    })
}

/// Great-circle distance (km) and initial bearing (degrees) from `a` to `b`.
pub fn path_to(a: LatLon, b: LatLon) -> Path {
    let r = std::f64::consts::PI / 180.0;
    let (f1, f2, dl) = (a.lat * r, b.lat * r, (b.lon - a.lon) * r);
    // V8's sin and cos (crate::v8math), so the distance is the same double as the TypeScript's
    let (sin, cos) = (crate::v8math::sin, crate::v8math::cos);
    let c = sin(f1) * sin(f2) + cos(f1) * cos(f2) * cos(dl);
    let km = 6371.0 * libm::acos(c.clamp(-1.0, 1.0));
    let y = sin(dl) * cos(f2);
    let x = cos(f1) * sin(f2) - sin(f1) * cos(f2) * cos(dl);
    // JavaScript's % keeps the sign of the dividend; the sum is positive here, so rem_euclid is the same
    Path {
        km,
        bearing: (crate::v8math::atan2(y, x) / r + 360.0) % 360.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_squares_to_coordinates_and_paths() {
        assert_eq!(
            grid_to_lat_lon("FN20"),
            Some(LatLon {
                lat: 40.5,
                lon: -75.0
            })
        );
        let p = grid_to_lat_lon("JJ00aa").unwrap();
        assert!((p.lat - 0.0208).abs() < 0.001 && (p.lon - 0.0417).abs() < 0.001);
        assert_eq!(grid_to_lat_lon("ZZ99"), None);
        let d = path_to(
            grid_to_lat_lon("FN20").unwrap(),
            grid_to_lat_lon("IO91").unwrap(),
        );
        assert!(
            d.km > 5400.0 && d.km < 5800.0 && d.bearing > 45.0 && d.bearing < 56.0,
            "{d:?}"
        );
    }

    #[test]
    fn locator_shapes() {
        assert!(grid_to_lat_lon("DM79wa").is_some());
        assert!(grid_to_lat_lon("DM79wa55").is_some());
        assert!(grid_to_lat_lon("DM79wa55xx").is_some());
        assert!(grid_to_lat_lon("DM79w").is_none());
        assert!(grid_to_lat_lon("DM79wa5").is_none());
        assert!(grid_to_lat_lon("DM79wy").is_none());
        assert!(grid_to_lat_lon("").is_none());
        assert!(grid_to_lat_lon("SA00").is_none());
        let same = path_to(LatLon { lat: 1.0, lon: 1.0 }, LatLon { lat: 1.0, lon: 1.0 });
        assert_eq!(same.km, 0.0);
    }
}
