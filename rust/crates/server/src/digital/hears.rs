//! Who can hear us on a band (`digital/hears.ts`): the queries; the sums are in `w1giv_core::digital::hears`.

use super::{Ctx, R, lock, maybe_text, number, record, rows, text};
use rusqlite::params;
use std::sync::{Arc, Mutex};
use w1giv_core::digital::hears::{Answered, At, Evidence, NEAR_MS, Pt, THEM_MS};
use w1giv_core::digital::messages::{What, read};
use w1giv_core::geo::grid_to_lat_lon;
use w1giv_core::jsutil;

/// The evidence last read, for one station and band.
pub struct Cached {
    key: String,
    made: i64,
    ev: Arc<Mutex<Evidence>>,
}

/// Everything known about who hears us on a band; read from the database at most every 8 s.
pub fn evidence(cx: &Ctx, me: &str, band: &str) -> R<Arc<Mutex<Evidence>>> {
    let key = format!("{me}|{band}");
    if let Some(c) = &*lock(&cx.state().evidence)
        && c.key == key
        && (0..8000).contains(&(cx.now - c.made))
    {
        return Ok(c.ev.clone());
    }
    record::flush_messages(cx.app);
    let b = band.to_uppercase();
    let s = |ms: i64| (cx.now - ms).div_euclid(1000);
    let mut ev = Evidence::default();
    let reports = rows(
        cx.c,
        "SELECT rx_call, rx_grid, snr, at FROM psk_reports WHERE call = ? AND at >= ? AND upper(band) = ? ORDER BY at",
        params![me, s(THEM_MS), b],
        |r| Ok((text(r, 0)?, text(r, 1)?, number(r, 2)?, super::int(r, 3)?)),
    )?;
    for (rx, grid, snr, at) in reports {
        ev.them.insert(rx.clone(), At { at: at * 1000, snr });
        if at >= s(NEAR_MS)
            && let Some(pos) = grid_to_lat_lon(&grid)
        {
            ev.rx.insert(
                rx,
                Pt {
                    pos,
                    at: at * 1000,
                    snr,
                },
            );
        }
    }
    let near = rows(
        cx.c,
        "SELECT rx_call, snr, MAX(at) AS at FROM psk_ref_tx WHERE band = ? AND at >= ? GROUP BY rx_call",
        params![b, s(NEAR_MS)],
        |r| Ok((text(r, 0)?, number(r, 1)?, super::int(r, 2)?)),
    )?;
    for (rx, snr, at) in near {
        ev.near.insert(rx, At { at: at * 1000, snr });
    }
    let to_us = rows(
        cx.c,
        "SELECT call, at, message FROM digital_messages WHERE to_call = ? AND at >= ? AND band = ? ORDER BY at",
        params![me, cx.now - THEM_MS, b],
        |r| Ok((maybe_text(r, 0)?, super::int(r, 1)?, text(r, 2)?)),
    )?;
    for (call, at, message) in to_us {
        let Some(call) = call.filter(|c| !c.is_empty()) else {
            continue;
        };
        let m = read(&message, me);
        let snr = match &m.report {
            Some(r) => Some(jsutil::number(r)),
            None => ev.answered.get(&call).and_then(|a| a.snr),
        };
        ev.answered.insert(
            call,
            Answered {
                at,
                snr,
                called: matches!(m.what, What::Grid | What::Call),
            },
        );
    }
    let ev = Arc::new(Mutex::new(ev));
    *lock(&cx.state().evidence) = Some(Cached {
        key,
        made: cx.now,
        ev: ev.clone(),
    });
    Ok(ev)
}
