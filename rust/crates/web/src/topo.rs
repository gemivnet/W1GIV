//! A small TopoJSON reader for the land outline (Natural Earth through world-atlas, ISC licence: assets/LICENSE-world-atlas.txt).
use serde_json::Value;
pub type Pt = (f64, f64);
static LAND: &str = include_str!("../assets/land-110m.json");

/// Every ring of the land layer as (lon, lat) points.
pub fn land_rings() -> Vec<Vec<Pt>> {
    let topo: Value = serde_json::from_str(LAND).unwrap_or(Value::Null);
    let (sx, sy, tx, ty) = {
        let t = &topo["transform"];
        (
            t["scale"][0].as_f64().unwrap_or(1.0),
            t["scale"][1].as_f64().unwrap_or(1.0),
            t["translate"][0].as_f64().unwrap_or(0.0),
            t["translate"][1].as_f64().unwrap_or(0.0),
        )
    };
    // arcs are delta encoded
    let arcs: Vec<Vec<Pt>> = topo["arcs"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|arc| {
                    let (mut x, mut y) = (0.0, 0.0);
                    arc.as_array()
                        .map(|pts| {
                            pts.iter()
                                .map(|p| {
                                    x += p[0].as_f64().unwrap_or(0.0);
                                    y += p[1].as_f64().unwrap_or(0.0);
                                    (x * sx + tx, y * sy + ty)
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    let ring = |idx: &Value| -> Vec<Pt> {
        let mut out: Vec<Pt> = vec![];
        for i in idx.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let i = i.as_i64().unwrap_or(0);
            let mut pts: Vec<Pt> = if i >= 0 {
                arcs[i as usize].clone()
            } else {
                let mut p = arcs[(!i) as usize].clone();
                p.reverse();
                p
            };
            if !out.is_empty() {
                pts.remove(0);
            }
            out.extend(pts);
        }
        out
    };
    let mut rings = vec![];
    for g in topo["objects"]["land"]["geometries"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
    {
        match g["type"].as_str() {
            Some("Polygon") => {
                for r in g["arcs"].as_array().into_iter().flatten() {
                    rings.push(ring(r));
                }
            }
            Some("MultiPolygon") => {
                for p in g["arcs"].as_array().into_iter().flatten() {
                    for r in p.as_array().into_iter().flatten() {
                        rings.push(ring(r));
                    }
                }
            }
            _ => {}
        }
    }
    rings
}

static COUNTRIES: &str = include_str!("../assets/countries-110m.json");
/// The interior borders of the country layer (topojson-client's `mesh(topo, countries, (a, b) => a !== b)`): every arc that
/// two different countries share, as its own line of (lon, lat) points.
pub fn border_lines() -> Vec<Vec<Pt>> {
    let topo: Value = serde_json::from_str(COUNTRIES).unwrap_or(Value::Null);
    let t = &topo["transform"];
    let (sx, sy, tx, ty) = (
        t["scale"][0].as_f64().unwrap_or(1.0),
        t["scale"][1].as_f64().unwrap_or(1.0),
        t["translate"][0].as_f64().unwrap_or(0.0),
        t["translate"][1].as_f64().unwrap_or(0.0),
    );
    let arcs: Vec<Vec<Pt>> = topo["arcs"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|arc| {
                    let (mut x, mut y) = (0.0, 0.0);
                    arc.as_array()
                        .map(|pts| {
                            pts.iter()
                                .map(|p| {
                                    x += p[0].as_f64().unwrap_or(0.0);
                                    y += p[1].as_f64().unwrap_or(0.0);
                                    (x * sx + tx, y * sy + ty)
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    // which countries use each arc, in order
    let mut users: Vec<Vec<usize>> = vec![vec![]; arcs.len()];
    fn walk(v: &Value, g: usize, users: &mut Vec<Vec<usize>>) {
        match v {
            Value::Array(a) => {
                for x in a {
                    walk(x, g, users);
                }
            }
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    let i = if i < 0 { !i } else { i } as usize;
                    if i < users.len() {
                        users[i].push(g);
                    }
                }
            }
            _ => {}
        }
    }
    for (g, geom) in topo["objects"]["countries"]["geometries"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        walk(&geom["arcs"], g, &mut users);
    }
    arcs.into_iter()
        .zip(users)
        .filter(|(_, u)| !u.is_empty() && u[0] != u[u.len() - 1])
        .map(|(a, _)| a)
        .collect()
}
