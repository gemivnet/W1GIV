//! A power to try (`digital/power.ts`): the queries; the advice is in `w1giv_core::digital::power`.

use super::awards::maybe_number;
use super::{Ctx, R, row, rows, text};
use rusqlite::params;
use std::collections::HashMap;
use w1giv_core::digital::power::{
    self as core, Ask, BOOST_BANDS, BOOST_MAX_W, PowerAdvice, SPAN_S, gain,
};
use w1giv_core::jsutil;

/// Never more than the radio has already run on the band without trouble this month, or 50 W (80 m: 30 W).
fn cap_of(cx: &Ctx, band: &str) -> R<f64> {
    if !BOOST_BANDS.contains(&band) {
        return Ok(if band == "80M" { 30.0 } else { 0.0 });
    }
    let w = row(
        cx.c,
        "SELECT MAX(watts) w FROM perf_tx WHERE band = ? AND start > ? AND start <= ? AND fwd > 0.6 * watts AND swr < 2",
        params![band, cx.now - 30 * 86_400_000, cx.now],
        |r| maybe_number(r, 0),
    )?
    .flatten();
    Ok(BOOST_MAX_W.max(jsutil::round(w.unwrap_or(0.0))))
}

/// The latest report of us from each receiver, as it would be at `watts`.
pub fn reports_at(cx: &Ctx, me: &str, band: &str, watts: f64) -> R<HashMap<String, f64>> {
    let s = cx.now.div_euclid(1000) - SPAN_S;
    let tx = rows(
        cx.c,
        "SELECT start, watts FROM perf_tx WHERE band = ? AND start >= ? AND watts > 0 ORDER BY start",
        params![band, s * 1000 - 60_000],
        |r| Ok((super::int(r, 0)?, super::number(r, 1)?.unwrap_or(0.0))),
    )?;
    let heard = rows(
        cx.c,
        "SELECT rx_call AS c, snr, at FROM psk_reports WHERE call = ? AND upper(band) = ? AND at >= ? AND at <= ? AND snr IS NOT NULL ORDER BY at",
        params![me, band, s, cx.now.div_euclid(1000)],
        |r| {
            Ok((
                text(r, 0)?,
                super::number(r, 1)?.unwrap_or(0.0),
                super::int(r, 2)?,
            ))
        },
    )?;
    let mut out = HashMap::new();
    let mut i = 0;
    for (rx, snr, at) in heard {
        let at = at * 1000;
        while i + 1 < tx.len() && (tx[i + 1].0 - at).abs() <= (tx[i].0 - at).abs() {
            i += 1;
        }
        if let Some(&(start, w)) = tx.get(i)
            && (start - at).abs() < 20_000
        {
            out.insert(rx, snr + gain(w, watts));
        }
    }
    Ok(out)
}

pub fn suggest_power(
    cx: &Ctx,
    me: &str,
    band: &str,
    watts: f64,
    target: Option<&str>,
    no_more: bool,
) -> R<Option<PowerAdvice>> {
    let band = band.to_uppercase();
    let cap = cap_of(cx, &band)?;
    if cap == 0.0 || watts.is_nan() || watts < 1.0 {
        return Ok(None);
    }
    let reps = reports_at(cx, me, &band, watts)?;
    Ok(core::suggest(
        &reps,
        &Ask {
            band: &band,
            watts,
            cap,
            target,
            no_more,
        },
    ))
}
