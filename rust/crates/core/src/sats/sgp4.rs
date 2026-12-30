//! SGP4 and SDP4 as satellite.js 7.2.0 computes them (`twoline2satrec`, `sgp4init`, `initl`, `dscom`, `dpper`,
//! `dsinit`, `dspace`, `sgp4`, `gstime`), with its constants and the same order of every operation, in the improved
//! ("i") mode the TypeScript server uses. Not satellite.js' own API: only what `src/features/sats.ts` calls.
//! satellite.js is MIT licensed (copyright Shashwat Kandadai, UCSC); the model is Vallado's.
#![allow(clippy::excessive_precision, clippy::too_many_arguments)]

use super::fdlibm::{cos, sin};
use crate::jsutil;

const PI: f64 = std::f64::consts::PI;
const TWO_PI: f64 = PI * 2.0;
const DEG2RAD: f64 = PI / 180.0;
const EARTH_RADIUS: f64 = 6378.135;
const MU: f64 = 398600.8;
const J2: f64 = 0.001082616;
const J3: f64 = -0.00000253881;
const J4: f64 = -0.00000165597;
const J3OJ2: f64 = J3 / J2;
const X2O3: f64 = 2.0 / 3.0;
const XPDOTP: f64 = 1440.0 / (2.0 * PI);

/// `60 / sqrt(radius^3 / mu)`.
fn xke() -> f64 {
    60.0 / ((EARTH_RADIUS * EARTH_RADIUS * EARTH_RADIUS) / MU).sqrt()
}

/// JavaScript's `**`.
fn pow(x: f64, y: f64) -> f64 {
    if y.is_nan() || (x.abs() == 1.0 && y.is_infinite()) {
        f64::NAN
    } else {
        x.powf(y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// Position (km) and velocity (km/s) in the TEME frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub position: Vec3,
    pub velocity: Vec3,
}

/// Deep-space terms (`dscom`, `dsinit`), and the resonance integrator's state.
#[derive(Debug, Clone, Default)]
struct Deep {
    irez: i32,
    d2201: f64,
    d2211: f64,
    d3210: f64,
    d3222: f64,
    d4410: f64,
    d4422: f64,
    d5220: f64,
    d5232: f64,
    d5421: f64,
    d5433: f64,
    dedt: f64,
    del1: f64,
    del2: f64,
    del3: f64,
    didt: f64,
    dmdt: f64,
    dnodt: f64,
    domdt: f64,
    e3: f64,
    ee2: f64,
    peo: f64,
    pgho: f64,
    pho: f64,
    pinco: f64,
    plo: f64,
    se2: f64,
    se3: f64,
    sgh2: f64,
    sgh3: f64,
    sgh4: f64,
    sh2: f64,
    sh3: f64,
    si2: f64,
    si3: f64,
    sl2: f64,
    sl3: f64,
    sl4: f64,
    xfact: f64,
    xgh2: f64,
    xgh3: f64,
    xgh4: f64,
    xh2: f64,
    xh3: f64,
    xi2: f64,
    xi3: f64,
    xl2: f64,
    xl3: f64,
    xl4: f64,
    xlamo: f64,
    zmol: f64,
    zmos: f64,
    atime: f64,
    xli: f64,
    xni: f64,
}

/// An initialised element set. Propagating a resonant deep-space orbit keeps the integrator's state here, which does
/// not change any result (it restarts from the epoch whenever it would have to step back).
#[derive(Debug, Clone, Default)]
pub struct SatRec {
    /// The error of the last propagation (0: none), satellite.js' `SatRecError`.
    pub error: u8,
    pub jdsatepoch: f64,
    bstar: f64,
    inclo: f64,
    nodeo: f64,
    ecco: f64,
    argpo: f64,
    mo: f64,
    /// Mean motion, radians per minute (un-Kozai'd).
    pub no: f64,
    deep_space: bool,
    isimp: bool,
    aycof: f64,
    con41: f64,
    cc1: f64,
    cc4: f64,
    cc5: f64,
    d2: f64,
    d3: f64,
    d4: f64,
    delmo: f64,
    eta: f64,
    argpdot: f64,
    omgcof: f64,
    sinmao: f64,
    t: f64,
    t2cof: f64,
    t3cof: f64,
    t4cof: f64,
    t5cof: f64,
    x1mth2: f64,
    x7thm1: f64,
    mdot: f64,
    nodedot: f64,
    xlcof: f64,
    xmcof: f64,
    nodecf: f64,
    gsto: f64,
    ds: Deep,
}

fn jday(year: f64, mon: f64, day: f64, hr: f64, minute: f64, sec: f64, msec: f64) -> f64 {
    367.0 * year - (7.0 * (year + ((mon + 9.0) / 12.0).floor()) * 0.25).floor()
        + ((275.0 * mon) / 9.0).floor()
        + day
        + 1721013.5
        + ((msec / 60000.0 + sec / 60.0 + minute) / 60.0 + hr) / 24.0
}

/// `jday(new Date(ms))`.
pub fn jday_ms(ms: i64) -> f64 {
    use chrono::{Datelike, Timelike};
    let Some(d) = chrono::DateTime::from_timestamp_millis(ms) else {
        return f64::NAN;
    };
    jday(
        f64::from(d.year()),
        f64::from(d.month()),
        f64::from(d.day()),
        f64::from(d.hour()),
        f64::from(d.minute()),
        f64::from(d.second()),
        f64::from(d.timestamp_subsec_millis()),
    )
}

fn gstime_jd(jdut1: f64) -> f64 {
    let tut1 = (jdut1 - 2451545.0) / 36525.0;
    let mut temp = -6.2e-6 * tut1 * tut1 * tut1
        + 0.093104 * tut1 * tut1
        + (876600.0 * 3600.0 + 8640184.812866) * tut1
        + 67310.54841;
    temp = ((temp * DEG2RAD) / 240.0) % TWO_PI;
    if temp < 0.0 {
        temp += TWO_PI;
    }
    temp
}

/// `gstime(new Date(ms))`.
pub fn gstime_ms(ms: i64) -> f64 {
    gstime_jd(jday_ms(ms))
}

fn days2mdhms(year: f64, days: f64) -> (f64, f64, f64, f64, f64) {
    let lmonth: [f64; 12] = [
        31.0,
        if year % 4.0 == 0.0 { 29.0 } else { 28.0 },
        31.0,
        30.0,
        31.0,
        30.0,
        31.0,
        31.0,
        30.0,
        31.0,
        30.0,
        31.0,
    ];
    let dayofyr = days.floor();
    let mut i = 1usize;
    let mut inttemp = 0.0;
    while dayofyr > inttemp + lmonth[i - 1] && i < 12 {
        inttemp += lmonth[i - 1];
        i += 1;
    }
    let day = dayofyr - inttemp;
    let mut temp = (days - dayofyr) * 24.0;
    let hr = temp.floor();
    temp = (temp - hr) * 60.0;
    let minute = temp.floor();
    let sec = (temp - minute) * 60.0;
    (i as f64, day, hr, minute, sec)
}

/// `twoline2satrec`. The columns are JavaScript's (UTF-16 units) and a field that is no number is NaN, as there.
pub fn twoline2satrec(line1: &str, line2: &str) -> SatRec {
    let f1 = |a, b| jsutil::slice16(line1, a, b);
    let f2 = |a, b| jsutil::slice16(line2, a, b);
    let num = |s: String| jsutil::number(&s);
    let epochyr = num(f1(18, 20));
    let epochdays = num(f1(20, 32));
    let bstar = num(format!("{}.{}E{}", f1(53, 54), f1(54, 59), f1(59, 61)));
    let inclo = num(f2(8, 16)) * DEG2RAD;
    let nodeo = num(f2(17, 25)) * DEG2RAD;
    let ecc: String = f2(26, 33)
        .chars()
        .map(|c| {
            if jsutil::trim(c.encode_utf8(&mut [0; 4])).is_empty() {
                '0'
            } else {
                c
            }
        })
        .collect();
    let ecco = num(format!(".{ecc}"));
    let argpo = num(f2(34, 42)) * DEG2RAD;
    let mo = num(f2(43, 51)) * DEG2RAD;
    let no = num(f2(52, 63)) / XPDOTP;
    let year = if epochyr < 57.0 {
        epochyr + 2000.0
    } else {
        epochyr + 1900.0
    };
    let (mon, day, hr, minute, sec) = days2mdhms(year, epochdays);
    let jdsatepoch = jday(year, mon, day, hr, minute, sec, 0.0);
    let mut s = SatRec {
        jdsatepoch,
        bstar,
        inclo,
        nodeo,
        ecco,
        argpo,
        mo,
        no,
        ..SatRec::default()
    };
    s.init(jdsatepoch - 2433281.5);
    s
}

/// What `dscom` computes that `dsinit` needs (the rest goes straight into the record).
struct Com {
    sinim: f64,
    cosim: f64,
    emsq: f64,
    s1: f64,
    s2: f64,
    s3: f64,
    s4: f64,
    s5: f64,
    ss1: f64,
    ss2: f64,
    ss3: f64,
    ss4: f64,
    ss5: f64,
    sz1: f64,
    sz3: f64,
    sz11: f64,
    sz13: f64,
    sz21: f64,
    sz23: f64,
    sz31: f64,
    sz33: f64,
    z1: f64,
    z3: f64,
    z11: f64,
    z13: f64,
    z21: f64,
    z23: f64,
    z31: f64,
    z33: f64,
}

/// One pass of `dscom`'s loop (first the sun, then the moon).
#[derive(Clone, Copy, Default)]
struct Body {
    s1: f64,
    s2: f64,
    s3: f64,
    s4: f64,
    s5: f64,
    s6: f64,
    s7: f64,
    z1: f64,
    z2: f64,
    z3: f64,
    z11: f64,
    z12: f64,
    z13: f64,
    z21: f64,
    z22: f64,
    z23: f64,
    z31: f64,
    z32: f64,
    z33: f64,
}

/// The mean elements the deep-space routines pass around.
struct Mean {
    em: f64,
    argpm: f64,
    inclm: f64,
    mm: f64,
    nodem: f64,
    nm: f64,
}

/// The elements `dpper` changes.
struct Periodic {
    ep: f64,
    inclp: f64,
    nodep: f64,
    argpp: f64,
    mp: f64,
}

impl SatRec {
    fn dscom(&mut self, epoch: f64) -> Com {
        const ZES: f64 = 0.01675;
        const ZEL: f64 = 0.0549;
        const C1SS: f64 = 2.9864797e-6;
        const C1L: f64 = 4.7968065e-7;
        const ZSINIS: f64 = 0.39785416;
        const ZCOSIS: f64 = 0.91744867;
        const ZCOSGS: f64 = 0.1945905;
        const ZSINGS: f64 = -0.98088458;
        let tc = 0.0;
        let nm = self.no;
        let em = self.ecco;
        let snodm = sin(self.nodeo);
        let cnodm = cos(self.nodeo);
        let sinomm = sin(self.argpo);
        let cosomm = cos(self.argpo);
        let sinim = sin(self.inclo);
        let cosim = cos(self.inclo);
        let emsq = em * em;
        let betasq = 1.0 - emsq;
        let rtemsq = betasq.sqrt();
        let day = epoch + 18261.5 + tc / 1440.0;
        let xnodce = (4.523602 - 9.2422029e-4 * day) % TWO_PI;
        let stem = sin(xnodce);
        let ctem = cos(xnodce);
        let zcosil = 0.91375164 - 0.03568096 * ctem;
        let zsinil = (1.0 - zcosil * zcosil).sqrt();
        let zsinhl = (0.089683511 * stem) / zsinil;
        let zcoshl = (1.0 - zsinhl * zsinhl).sqrt();
        let gam = 5.8351514 + 0.001944368 * day;
        let mut zx = (0.39785416 * stem) / zsinil;
        let zy = zcoshl * ctem + 0.91744867 * zsinhl * stem;
        zx = libm::atan2(zx, zy);
        zx += gam - xnodce;
        let zcosgl = cos(zx);
        let zsingl = sin(zx);
        let (mut zcosg, mut zsing, mut zcosi, mut zsini) = (ZCOSGS, ZSINGS, ZCOSIS, ZSINIS);
        let (mut zcosh, mut zsinh, mut cc) = (cnodm, snodm, C1SS);
        let xnoi = 1.0 / nm;
        let mut both = [Body::default(); 2];
        for (lsflg, out) in both.iter_mut().enumerate() {
            let a1 = zcosg * zcosh + zsing * zcosi * zsinh;
            let a3 = -zsing * zcosh + zcosg * zcosi * zsinh;
            let a7 = -zcosg * zsinh + zsing * zcosi * zcosh;
            let a8 = zsing * zsini;
            let a9 = zsing * zsinh + zcosg * zcosi * zcosh;
            let a10 = zcosg * zsini;
            let a2 = cosim * a7 + sinim * a8;
            let a4 = cosim * a9 + sinim * a10;
            let a5 = -sinim * a7 + cosim * a8;
            let a6 = -sinim * a9 + cosim * a10;
            let x1 = a1 * cosomm + a2 * sinomm;
            let x2 = a3 * cosomm + a4 * sinomm;
            let x3 = -a1 * sinomm + a2 * cosomm;
            let x4 = -a3 * sinomm + a4 * cosomm;
            let x5 = a5 * sinomm;
            let x6 = a6 * sinomm;
            let x7 = a5 * cosomm;
            let x8 = a6 * cosomm;
            let b = out;
            b.z31 = 12.0 * x1 * x1 - 3.0 * x3 * x3;
            b.z32 = 24.0 * x1 * x2 - 6.0 * x3 * x4;
            b.z33 = 12.0 * x2 * x2 - 3.0 * x4 * x4;
            b.z1 = 3.0 * (a1 * a1 + a2 * a2) + b.z31 * emsq;
            b.z2 = 6.0 * (a1 * a3 + a2 * a4) + b.z32 * emsq;
            b.z3 = 3.0 * (a3 * a3 + a4 * a4) + b.z33 * emsq;
            b.z11 = -6.0 * a1 * a5 + emsq * (-24.0 * x1 * x7 - 6.0 * x3 * x5);
            b.z12 = -6.0 * (a1 * a6 + a3 * a5)
                + emsq * (-24.0 * (x2 * x7 + x1 * x8) + -6.0 * (x3 * x6 + x4 * x5));
            b.z13 = -6.0 * a3 * a6 + emsq * (-24.0 * x2 * x8 - 6.0 * x4 * x6);
            b.z21 = 6.0 * a2 * a5 + emsq * (24.0 * x1 * x5 - 6.0 * x3 * x7);
            b.z22 = 6.0 * (a4 * a5 + a2 * a6)
                + emsq * (24.0 * (x2 * x5 + x1 * x6) - 6.0 * (x4 * x7 + x3 * x8));
            b.z23 = 6.0 * a4 * a6 + emsq * (24.0 * x2 * x6 - 6.0 * x4 * x8);
            b.z1 = b.z1 + b.z1 + betasq * b.z31;
            b.z2 = b.z2 + b.z2 + betasq * b.z32;
            b.z3 = b.z3 + b.z3 + betasq * b.z33;
            b.s3 = cc * xnoi;
            b.s2 = (-0.5 * b.s3) / rtemsq;
            b.s4 = b.s3 * rtemsq;
            b.s1 = -15.0 * em * b.s4;
            b.s5 = x1 * x3 + x2 * x4;
            b.s6 = x2 * x3 + x1 * x4;
            b.s7 = x2 * x4 - x1 * x3;
            if lsflg == 0 {
                zcosg = zcosgl;
                zsing = zsingl;
                zcosi = zcosil;
                zsini = zsinil;
                zcosh = zcoshl * cnodm + zsinhl * snodm;
                zsinh = snodm * zcoshl - cnodm * zsinhl;
                cc = C1L;
            }
        }
        let [sun, moon] = both;
        let d = &mut self.ds;
        d.zmol = (4.7199672 + (0.2299715 * day - gam)) % TWO_PI;
        d.zmos = (6.2565837 + 0.017201977 * day) % TWO_PI;
        d.se2 = 2.0 * sun.s1 * sun.s6;
        d.se3 = 2.0 * sun.s1 * sun.s7;
        d.si2 = 2.0 * sun.s2 * sun.z12;
        d.si3 = 2.0 * sun.s2 * (sun.z13 - sun.z11);
        d.sl2 = -2.0 * sun.s3 * sun.z2;
        d.sl3 = -2.0 * sun.s3 * (sun.z3 - sun.z1);
        d.sl4 = -2.0 * sun.s3 * (-21.0 - 9.0 * emsq) * ZES;
        d.sgh2 = 2.0 * sun.s4 * sun.z32;
        d.sgh3 = 2.0 * sun.s4 * (sun.z33 - sun.z31);
        d.sgh4 = -18.0 * sun.s4 * ZES;
        d.sh2 = -2.0 * sun.s2 * sun.z22;
        d.sh3 = -2.0 * sun.s2 * (sun.z23 - sun.z21);
        d.ee2 = 2.0 * moon.s1 * moon.s6;
        d.e3 = 2.0 * moon.s1 * moon.s7;
        d.xi2 = 2.0 * moon.s2 * moon.z12;
        d.xi3 = 2.0 * moon.s2 * (moon.z13 - moon.z11);
        d.xl2 = -2.0 * moon.s3 * moon.z2;
        d.xl3 = -2.0 * moon.s3 * (moon.z3 - moon.z1);
        d.xl4 = -2.0 * moon.s3 * (-21.0 - 9.0 * emsq) * ZEL;
        d.xgh2 = 2.0 * moon.s4 * moon.z32;
        d.xgh3 = 2.0 * moon.s4 * (moon.z33 - moon.z31);
        d.xgh4 = -18.0 * moon.s4 * ZEL;
        d.xh2 = -2.0 * moon.s2 * moon.z22;
        d.xh3 = -2.0 * moon.s2 * (moon.z23 - moon.z21);
        Com {
            sinim,
            cosim,
            emsq,
            s1: moon.s1,
            s2: moon.s2,
            s3: moon.s3,
            s4: moon.s4,
            s5: moon.s5,
            ss1: sun.s1,
            ss2: sun.s2,
            ss3: sun.s3,
            ss4: sun.s4,
            ss5: sun.s5,
            sz1: sun.z1,
            sz3: sun.z3,
            sz11: sun.z11,
            sz13: sun.z13,
            sz21: sun.z21,
            sz23: sun.z23,
            sz31: sun.z31,
            sz33: sun.z33,
            z1: moon.z1,
            z3: moon.z3,
            z11: moon.z11,
            z13: moon.z13,
            z21: moon.z21,
            z23: moon.z23,
            z31: moon.z31,
            z33: moon.z33,
        }
    }

    /// The long-period lunar and solar periodics (not applied by the call at initialisation, which changes nothing).
    fn dpper(&self, p: &mut Periodic) {
        const ZNS: f64 = 1.19459e-5;
        const ZES: f64 = 0.01675;
        const ZNL: f64 = 1.5835218e-4;
        const ZEL: f64 = 0.0549;
        let d = &self.ds;
        let t = self.t;
        let mut zm = d.zmos + ZNS * t;
        let mut zf = zm + 2.0 * ZES * sin(zm);
        let mut sinzf = sin(zf);
        let mut f2 = 0.5 * sinzf * sinzf - 0.25;
        let mut f3 = -0.5 * sinzf * cos(zf);
        let ses = d.se2 * f2 + d.se3 * f3;
        let sis = d.si2 * f2 + d.si3 * f3;
        let sls = d.sl2 * f2 + d.sl3 * f3 + d.sl4 * sinzf;
        let sghs = d.sgh2 * f2 + d.sgh3 * f3 + d.sgh4 * sinzf;
        let shs = d.sh2 * f2 + d.sh3 * f3;
        zm = d.zmol + ZNL * t;
        zf = zm + 2.0 * ZEL * sin(zm);
        sinzf = sin(zf);
        f2 = 0.5 * sinzf * sinzf - 0.25;
        f3 = -0.5 * sinzf * cos(zf);
        let sel = d.ee2 * f2 + d.e3 * f3;
        let sil = d.xi2 * f2 + d.xi3 * f3;
        let sll = d.xl2 * f2 + d.xl3 * f3 + d.xl4 * sinzf;
        let sghl = d.xgh2 * f2 + d.xgh3 * f3 + d.xgh4 * sinzf;
        let shll = d.xh2 * f2 + d.xh3 * f3;
        let mut pe = ses + sel;
        let mut pinc = sis + sil;
        let mut pl = sls + sll;
        let mut pgh = sghs + sghl;
        let mut ph = shs + shll;
        pe -= d.peo;
        pinc -= d.pinco;
        pl -= d.plo;
        pgh -= d.pgho;
        ph -= d.pho;
        p.inclp += pinc;
        p.ep += pe;
        let sinip = sin(p.inclp);
        let cosip = cos(p.inclp);
        if p.inclp >= 0.2 {
            ph /= sinip;
            pgh -= cosip * ph;
            p.argpp += pgh;
            p.nodep += ph;
            p.mp += pl;
        } else {
            // Lyddane's modification
            let sinop = sin(p.nodep);
            let cosop = cos(p.nodep);
            let mut alfdp = sinip * sinop;
            let mut betdp = sinip * cosop;
            let dalf = ph * cosop + pinc * cosip * sinop;
            let dbet = -ph * sinop + pinc * cosip * cosop;
            alfdp += dalf;
            betdp += dbet;
            p.nodep %= TWO_PI;
            let mut xls = p.mp + p.argpp + cosip * p.nodep;
            let dls = pl + pgh - pinc * p.nodep * sinip;
            xls += dls;
            let xnoh = p.nodep;
            p.nodep = libm::atan2(alfdp, betdp);
            if (xnoh - p.nodep).abs() > PI {
                if p.nodep < xnoh {
                    p.nodep += TWO_PI;
                } else {
                    p.nodep -= TWO_PI;
                }
            }
            p.mp += pl;
            p.argpp = xls - p.mp - cosip * p.nodep;
        }
    }

    fn dsinit(&mut self, c: &Com, xpidot: f64, eccsq: f64) {
        const Q22: f64 = 1.7891679e-6;
        const Q31: f64 = 2.1460748e-6;
        const Q33: f64 = 2.2123015e-7;
        const ROOT22: f64 = 1.7891679e-6;
        const ROOT44: f64 = 7.3636953e-9;
        const ROOT54: f64 = 2.1765803e-9;
        const RPTIM: f64 = 4.37526908801129966e-3;
        const ROOT32: f64 = 3.7393792e-7;
        const ROOT52: f64 = 1.1428639e-7;
        const ZNL: f64 = 1.5835218e-4;
        const ZNS: f64 = 1.19459e-5;
        let (nm, mut em, inclm) = (self.no, self.ecco, self.inclo);
        let mut emsq = c.emsq;
        let (sinim, cosim) = (c.sinim, c.cosim);
        let no = self.no;
        let d = &mut self.ds;
        d.irez = 0;
        if nm < 0.0052359877 && nm > 0.0034906585 {
            d.irez = 1;
        }
        if (8.26e-3..=9.24e-3).contains(&nm) && em >= 0.5 {
            d.irez = 2;
        }
        let ses = c.ss1 * ZNS * c.ss5;
        let sis = c.ss2 * ZNS * (c.sz11 + c.sz13);
        let sls = -ZNS * c.ss3 * (c.sz1 + c.sz3 - 14.0 - 6.0 * emsq);
        let sghs = c.ss4 * ZNS * (c.sz31 + c.sz33 - 6.0);
        let mut shs = -ZNS * c.ss2 * (c.sz21 + c.sz23);
        if !(5.2359877e-2..=PI - 5.2359877e-2).contains(&inclm) && !inclm.is_nan() {
            shs = 0.0;
        }
        if sinim != 0.0 {
            shs /= sinim;
        }
        let sgs = sghs - cosim * shs;
        d.dedt = ses + c.s1 * ZNL * c.s5;
        d.didt = sis + c.s2 * ZNL * (c.z11 + c.z13);
        d.dmdt = sls - ZNL * c.s3 * (c.z1 + c.z3 - 14.0 - 6.0 * emsq);
        let sghl = c.s4 * ZNL * (c.z31 + c.z33 - 6.0);
        let mut shll = -ZNL * c.s2 * (c.z21 + c.z23);
        if !(5.2359877e-2..=PI - 5.2359877e-2).contains(&inclm) && !inclm.is_nan() {
            shll = 0.0;
        }
        d.domdt = sgs + sghl;
        d.dnodt = shs;
        if sinim != 0.0 {
            d.domdt -= (cosim / sinim) * shll;
            d.dnodt += shll / sinim;
        }
        // t and tc are zero at initialisation
        let theta = (self.gsto + 0.0 * RPTIM) % TWO_PI;
        em += d.dedt * 0.0;
        if d.irez != 0 {
            let aonv = pow(nm / xke(), X2O3);
            if d.irez == 2 {
                let cosisq = cosim * cosim;
                em = self.ecco;
                emsq = eccsq;
                let eoc = em * emsq;
                let g201 = -0.306 - (em - 0.64) * 0.44;
                let (g211, g310, g322, g410, g422, g520);
                if em <= 0.65 {
                    g211 = 3.616 - 13.247 * em + 16.29 * emsq;
                    g310 = -19.302 + 117.39 * em - 228.419 * emsq + 156.591 * eoc;
                    g322 = -18.9068 + 109.7927 * em - 214.6334 * emsq + 146.5816 * eoc;
                    g410 = -41.122 + 242.694 * em - 471.094 * emsq + 313.953 * eoc;
                    g422 = -146.407 + 841.88 * em - 1629.014 * emsq + 1083.435 * eoc;
                    g520 = -532.114 + 3017.977 * em - 5740.032 * emsq + 3708.276 * eoc;
                } else {
                    g211 = -72.099 + 331.819 * em - 508.738 * emsq + 266.724 * eoc;
                    g310 = -346.844 + 1582.851 * em - 2415.925 * emsq + 1246.113 * eoc;
                    g322 = -342.585 + 1554.908 * em - 2366.899 * emsq + 1215.972 * eoc;
                    g410 = -1052.797 + 4758.686 * em - 7193.992 * emsq + 3651.957 * eoc;
                    g422 = -3581.69 + 16178.11 * em - 24462.77 * emsq + 12422.52 * eoc;
                    g520 = if em > 0.715 {
                        -5149.66 + 29936.92 * em - 54087.36 * emsq + 31324.56 * eoc
                    } else {
                        1464.74 - 4664.75 * em + 3763.64 * emsq
                    };
                }
                let (g533, g521, g532);
                if em < 0.7 {
                    g533 = -919.2277 + 4988.61 * em - 9064.77 * emsq + 5542.21 * eoc;
                    g521 = -822.71072 + 4568.6173 * em - 8491.4146 * emsq + 5337.524 * eoc;
                    g532 = -853.666 + 4690.25 * em - 8624.77 * emsq + 5341.4 * eoc;
                } else {
                    g533 = -37995.78 + 161616.52 * em - 229838.2 * emsq + 109377.94 * eoc;
                    g521 = -51752.104 + 218913.95 * em - 309468.16 * emsq + 146349.42 * eoc;
                    g532 = -40023.88 + 170470.89 * em - 242699.48 * emsq + 115605.82 * eoc;
                }
                let sini2 = sinim * sinim;
                let f220 = 0.75 * (1.0 + 2.0 * cosim + cosisq);
                let f221 = 1.5 * sini2;
                let f321 = 1.875 * sinim * (1.0 - 2.0 * cosim - 3.0 * cosisq);
                let f322 = -1.875 * sinim * (1.0 + 2.0 * cosim - 3.0 * cosisq);
                let f441 = 35.0 * sini2 * f220;
                let f442 = 39.375 * sini2 * sini2;
                let f522 = 9.84375
                    * sinim
                    * (sini2 * (1.0 - 2.0 * cosim - 5.0 * cosisq)
                        + 0.33333333 * (-2.0 + 4.0 * cosim + 6.0 * cosisq));
                let f523 = sinim
                    * (4.92187512 * sini2 * (-2.0 - 4.0 * cosim + 10.0 * cosisq)
                        + 6.56250012 * (1.0 + 2.0 * cosim - 3.0 * cosisq));
                let f542 = 29.53125
                    * sinim
                    * (2.0 - 8.0 * cosim + cosisq * (-12.0 + 8.0 * cosim + 10.0 * cosisq));
                let f543 = 29.53125
                    * sinim
                    * (-2.0 - 8.0 * cosim + cosisq * (12.0 + 8.0 * cosim - 10.0 * cosisq));
                let xno2 = nm * nm;
                let ainv2 = aonv * aonv;
                let mut temp1 = 3.0 * xno2 * ainv2;
                let mut temp = temp1 * ROOT22;
                d.d2201 = temp * f220 * g201;
                d.d2211 = temp * f221 * g211;
                temp1 *= aonv;
                temp = temp1 * ROOT32;
                d.d3210 = temp * f321 * g310;
                d.d3222 = temp * f322 * g322;
                temp1 *= aonv;
                temp = 2.0 * temp1 * ROOT44;
                d.d4410 = temp * f441 * g410;
                d.d4422 = temp * f442 * g422;
                temp1 *= aonv;
                temp = temp1 * ROOT52;
                d.d5220 = temp * f522 * g520;
                d.d5232 = temp * f523 * g532;
                temp = 2.0 * temp1 * ROOT54;
                d.d5421 = temp * f542 * g521;
                d.d5433 = temp * f543 * g533;
                d.xlamo = (self.mo + self.nodeo + self.nodeo - (theta + theta)) % TWO_PI;
                d.xfact = self.mdot + d.dmdt + 2.0 * (self.nodedot + d.dnodt - RPTIM) - no;
                emsq = c.emsq;
            }
            if d.irez == 1 {
                let g200 = 1.0 + emsq * (-2.5 + 0.8125 * emsq);
                let g310 = 1.0 + 2.0 * emsq;
                let g300 = 1.0 + emsq * (-6.0 + 6.60937 * emsq);
                let f220 = 0.75 * (1.0 + cosim) * (1.0 + cosim);
                let f311 = 0.9375 * sinim * sinim * (1.0 + 3.0 * cosim) - 0.75 * (1.0 + cosim);
                let mut f330 = 1.0 + cosim;
                f330 = 1.875 * f330 * f330 * f330;
                let mut del1 = 3.0 * nm * nm * aonv * aonv;
                d.del2 = 2.0 * del1 * f220 * g200 * Q22;
                d.del3 = 3.0 * del1 * f330 * g300 * Q33 * aonv;
                del1 = del1 * f311 * g310 * Q31 * aonv;
                d.del1 = del1;
                d.xlamo = (self.mo + self.nodeo + self.argpo - theta) % TWO_PI;
                d.xfact = self.mdot + xpidot + d.dmdt + d.domdt + d.dnodt - (no + RPTIM);
            }
            d.xli = d.xlamo;
            d.xni = no;
            d.atime = 0.0;
        }
        let _ = (em, emsq);
    }

    /// Secular effects of the sun and moon, and the resonance integrator.
    fn dspace(&mut self, m: &mut Mean) {
        const FASX2: f64 = 0.13130908;
        const FASX4: f64 = 2.8843198;
        const FASX6: f64 = 0.37448087;
        const G22: f64 = 5.7686396;
        const G32: f64 = 0.95240898;
        const G44: f64 = 1.8014998;
        const G52: f64 = 1.050833;
        const G54: f64 = 4.4108898;
        const RPTIM: f64 = 4.37526908801129966e-3;
        const STEPP: f64 = 720.0;
        const STEPN: f64 = -720.0;
        const STEP2: f64 = 259200.0;
        let (t, no, argpo, argpdot, gsto) = (self.t, self.no, self.argpo, self.argpdot, self.gsto);
        let d = &mut self.ds;
        let theta = (gsto + t * RPTIM) % TWO_PI;
        m.em += d.dedt * t;
        m.inclm += d.didt * t;
        m.argpm += d.domdt * t;
        m.nodem += d.dnodt * t;
        m.mm += d.dmdt * t;
        if d.irez == 0 {
            return;
        }
        if d.atime == 0.0 || t * d.atime <= 0.0 || t.abs() < d.atime.abs() {
            d.atime = 0.0;
            d.xni = no;
            d.xli = d.xlamo;
        }
        let delt = if t > 0.0 { STEPP } else { STEPN };
        let (mut xndt, mut xldot, mut xnddt);
        let ft;
        loop {
            let xli = d.xli;
            if d.irez != 2 {
                xndt = d.del1 * sin(xli - FASX2)
                    + d.del2 * sin(2.0 * (xli - FASX4))
                    + d.del3 * sin(3.0 * (xli - FASX6));
                xldot = d.xni + d.xfact;
                xnddt = d.del1 * cos(xli - FASX2)
                    + 2.0 * d.del2 * cos(2.0 * (xli - FASX4))
                    + 3.0 * d.del3 * cos(3.0 * (xli - FASX6));
                xnddt *= xldot;
            } else {
                let xomi = argpo + argpdot * d.atime;
                let x2omi = xomi + xomi;
                let x2li = xli + xli;
                xndt = d.d2201 * sin(x2omi + xli - G22)
                    + d.d2211 * sin(xli - G22)
                    + d.d3210 * sin(xomi + xli - G32)
                    + d.d3222 * sin(-xomi + xli - G32)
                    + d.d4410 * sin(x2omi + x2li - G44)
                    + d.d4422 * sin(x2li - G44)
                    + d.d5220 * sin(xomi + xli - G52)
                    + d.d5232 * sin(-xomi + xli - G52)
                    + d.d5421 * sin(xomi + x2li - G54)
                    + d.d5433 * sin(-xomi + x2li - G54);
                xldot = d.xni + d.xfact;
                xnddt = d.d2201 * cos(x2omi + xli - G22)
                    + d.d2211 * cos(xli - G22)
                    + d.d3210 * cos(xomi + xli - G32)
                    + d.d3222 * cos(-xomi + xli - G32)
                    + d.d5220 * cos(xomi + xli - G52)
                    + d.d5232 * cos(-xomi + xli - G52)
                    + 2.0
                        * (d.d4410 * cos(x2omi + x2li - G44)
                            + d.d4422 * cos(x2li - G44)
                            + d.d5421 * cos(xomi + x2li - G54)
                            + d.d5433 * cos(-xomi + x2li - G54));
                xnddt *= xldot;
            }
            // the integrator
            if (t - d.atime).abs() >= STEPP {
                d.xli += xldot * delt + xndt * STEP2;
                d.xni += xndt * delt + xnddt * STEP2;
                d.atime += delt;
            } else {
                ft = t - d.atime;
                break;
            }
        }
        m.nm = d.xni + xndt * ft + xnddt * ft * ft * 0.5;
        let xl = d.xli + xldot * ft + xndt * ft * ft * 0.5;
        m.mm = if d.irez != 1 {
            xl - 2.0 * m.nodem + 2.0 * theta
        } else {
            xl - m.nodem - m.argpm + theta
        };
        let dndt = m.nm - no;
        m.nm = no + dndt;
    }

    fn init(&mut self, epoch: f64) {
        const TEMP4: f64 = 1.5e-12;
        let ss = 78.0 / EARTH_RADIUS + 1.0;
        let qzms2ttemp = (120.0 - 78.0) / EARTH_RADIUS;
        let qzms2t = qzms2ttemp * qzms2ttemp * qzms2ttemp * qzms2ttemp;
        // initl
        let xke = xke();
        let eccsq = self.ecco * self.ecco;
        let omeosq = 1.0 - eccsq;
        let rteosq = omeosq.sqrt();
        let cosio = cos(self.inclo);
        let cosio2 = cosio * cosio;
        let ak = pow(xke / self.no, X2O3);
        let d1 = (0.75 * J2 * (3.0 * cosio2 - 1.0)) / (rteosq * omeosq);
        let mut del = d1 / (ak * ak);
        let adel = ak * (1.0 - del * del - del * (1.0 / 3.0 + (134.0 * del * del) / 81.0));
        del = d1 / (adel * adel);
        self.no /= 1.0 + del;
        let ao = pow(xke / self.no, X2O3);
        let sinio = sin(self.inclo);
        let po = ao * omeosq;
        let con42 = 1.0 - 5.0 * cosio2;
        self.con41 = -con42 - cosio2 - cosio2;
        let posq = po * po;
        let rp = ao * (1.0 - self.ecco);
        self.gsto = gstime_jd(epoch + 2433281.5);

        if omeosq >= 0.0 || self.no >= 0.0 {
            self.isimp = rp < 220.0 / EARTH_RADIUS + 1.0;
            let mut sfour = ss;
            let mut qzms24 = qzms2t;
            let perige = (rp - 1.0) * EARTH_RADIUS;
            if perige < 156.0 {
                sfour = perige - 78.0;
                if perige < 98.0 {
                    sfour = 20.0;
                }
                let qzms24temp = (120.0 - sfour) / EARTH_RADIUS;
                qzms24 = qzms24temp * qzms24temp * qzms24temp * qzms24temp;
                sfour = sfour / EARTH_RADIUS + 1.0;
            }
            let pinvsq = 1.0 / posq;
            let tsi = 1.0 / (ao - sfour);
            self.eta = ao * self.ecco * tsi;
            let etasq = self.eta * self.eta;
            let eeta = self.ecco * self.eta;
            let psisq = (1.0 - etasq).abs();
            let coef = qzms24 * pow(tsi, 4.0);
            let coef1 = coef / pow(psisq, 3.5);
            let cc2 = coef1
                * self.no
                * (ao * (1.0 + 1.5 * etasq + eeta * (4.0 + etasq))
                    + ((0.375 * J2 * tsi) / psisq)
                        * self.con41
                        * (8.0 + 3.0 * etasq * (8.0 + etasq)));
            self.cc1 = self.bstar * cc2;
            let mut cc3 = 0.0;
            if self.ecco > 1.0e-4 {
                cc3 = (-2.0 * coef * tsi * J3OJ2 * self.no * sinio) / self.ecco;
            }
            self.x1mth2 = 1.0 - cosio2;
            self.cc4 = 2.0
                * self.no
                * coef1
                * ao
                * omeosq
                * (self.eta * (2.0 + 0.5 * etasq) + self.ecco * (0.5 + 2.0 * etasq)
                    - ((J2 * tsi) / (ao * psisq))
                        * (-3.0 * self.con41 * (1.0 - 2.0 * eeta + etasq * (1.5 - 0.5 * eeta))
                            + 0.75
                                * self.x1mth2
                                * (2.0 * etasq - eeta * (1.0 + etasq))
                                * cos(2.0 * self.argpo)));
            self.cc5 = 2.0 * coef1 * ao * omeosq * (1.0 + 2.75 * (etasq + eeta) + eeta * etasq);
            let cosio4 = cosio2 * cosio2;
            let temp1 = 1.5 * J2 * pinvsq * self.no;
            let temp2 = 0.5 * temp1 * J2 * pinvsq;
            let temp3 = -0.46875 * J4 * pinvsq * pinvsq * self.no;
            self.mdot = self.no
                + 0.5 * temp1 * rteosq * self.con41
                + 0.0625 * temp2 * rteosq * (13.0 - 78.0 * cosio2 + 137.0 * cosio4);
            self.argpdot = -0.5 * temp1 * con42
                + 0.0625 * temp2 * (7.0 - 114.0 * cosio2 + 395.0 * cosio4)
                + temp3 * (3.0 - 36.0 * cosio2 + 49.0 * cosio4);
            let xhdot1 = -temp1 * cosio;
            self.nodedot = xhdot1
                + (0.5 * temp2 * (4.0 - 19.0 * cosio2) + 2.0 * temp3 * (3.0 - 7.0 * cosio2))
                    * cosio;
            let xpidot = self.argpdot + self.nodedot;
            self.omgcof = self.bstar * cc3 * cos(self.argpo);
            self.xmcof = 0.0;
            if self.ecco > 1.0e-4 {
                self.xmcof = (-X2O3 * coef * self.bstar) / eeta;
            }
            self.nodecf = 3.5 * omeosq * xhdot1 * self.cc1;
            self.t2cof = 1.5 * self.cc1;
            if (cosio + 1.0).abs() > 1.5e-12 {
                self.xlcof = (-0.25 * J3OJ2 * sinio * (3.0 + 5.0 * cosio)) / (1.0 + cosio);
            } else {
                self.xlcof = (-0.25 * J3OJ2 * sinio * (3.0 + 5.0 * cosio)) / TEMP4;
            }
            self.aycof = -0.5 * J3OJ2 * sinio;
            let delmotemp = 1.0 + self.eta * cos(self.mo);
            self.delmo = delmotemp * delmotemp * delmotemp;
            self.sinmao = sin(self.mo);
            self.x7thm1 = 7.0 * cosio2 - 1.0;
            if (2.0 * PI) / self.no >= 225.0 {
                self.deep_space = true;
                self.isimp = true;
                let com = self.dscom(epoch);
                self.dsinit(&com, xpidot, eccsq);
            }
            if !self.isimp {
                let cc1sq = self.cc1 * self.cc1;
                self.d2 = 4.0 * ao * tsi * cc1sq;
                let temp = (self.d2 * tsi * self.cc1) / 3.0;
                self.d3 = (17.0 * ao + sfour) * temp;
                self.d4 = 0.5 * temp * ao * tsi * (221.0 * ao + 31.0 * sfour) * self.cc1;
                self.t3cof = self.d2 + 2.0 * cc1sq;
                self.t4cof = 0.25 * (3.0 * self.d3 + self.cc1 * (12.0 * self.d2 + 10.0 * cc1sq));
                self.t5cof = 0.2
                    * (3.0 * self.d4
                        + 12.0 * self.cc1 * self.d3
                        + 6.0 * self.d2 * self.d2
                        + 15.0 * cc1sq * (2.0 * self.d2 + cc1sq));
            }
        }
        self.sgp4(0.0);
    }

    /// The epoch and the elements read from the two lines are all numbers.
    pub(super) fn finite(&self) -> bool {
        [
            self.jdsatepoch,
            self.bstar,
            self.inclo,
            self.nodeo,
            self.ecco,
            self.argpo,
            self.mo,
            self.no,
        ]
        .iter()
        .all(|v| v.is_finite())
    }

    /// Position and velocity `tsince` minutes after the epoch; None with `error` set when the model cannot say.
    pub fn sgp4(&mut self, tsince: f64) -> Option<State> {
        let xke = xke();
        let vkmpersec = (EARTH_RADIUS * xke) / 60.0;
        self.t = tsince;
        self.error = 0;
        // the deep space integrator walks to `tsince` in half days: past a century (only from nonsense) it would not end
        if self.deep_space && tsince.abs() > 5.3e7 {
            self.error = 1;
            return None;
        }
        let xmdf = self.mo + self.mdot * self.t;
        let argpdf = self.argpo + self.argpdot * self.t;
        let nodedf = self.nodeo + self.nodedot * self.t;
        let mut argpm = argpdf;
        let mut mm = xmdf;
        let t2 = self.t * self.t;
        let mut nodem = nodedf + self.nodecf * t2;
        let mut tempa = 1.0 - self.cc1 * self.t;
        let mut tempe = self.bstar * self.cc4 * self.t;
        let mut templ = self.t2cof * t2;
        if !self.isimp {
            let delomg = self.omgcof * self.t;
            let delmtemp = 1.0 + self.eta * cos(xmdf);
            let delm = self.xmcof * (delmtemp * delmtemp * delmtemp - self.delmo);
            let temp = delomg + delm;
            mm = xmdf + temp;
            argpm = argpdf - temp;
            let t3 = t2 * self.t;
            let t4 = t3 * self.t;
            tempa = tempa - self.d2 * t2 - self.d3 * t3 - self.d4 * t4;
            tempe += self.bstar * self.cc5 * (sin(mm) - self.sinmao);
            templ = templ + self.t3cof * t3 + t4 * (self.t4cof + self.t * self.t5cof);
        }
        let mut nm = self.no;
        let mut em = self.ecco;
        let mut inclm = self.inclo;
        if self.deep_space {
            let mut m = Mean {
                em,
                argpm,
                inclm,
                mm,
                nodem,
                nm,
            };
            self.dspace(&mut m);
            Mean {
                em,
                argpm,
                inclm,
                mm,
                nodem,
                nm,
            } = m;
        }
        if nm <= 0.0 {
            self.error = 2;
            return None;
        }
        let am = pow(xke / nm, X2O3) * tempa * tempa;
        nm = xke / pow(am, 1.5);
        em -= tempe;
        if !(-0.001..1.0).contains(&em) && !em.is_nan() {
            self.error = 1;
            return None;
        }
        if em < 1.0e-6 {
            em = 1.0e-6;
        }
        mm += self.no * templ;
        let mut xlm = mm + argpm + nodem;
        nodem %= TWO_PI;
        argpm %= TWO_PI;
        xlm %= TWO_PI;
        mm = (xlm - argpm - nodem) % TWO_PI;
        let sinim = sin(inclm);
        let cosim = cos(inclm);
        let mut p = Periodic {
            ep: em,
            inclp: inclm,
            nodep: nodem,
            argpp: argpm,
            mp: mm,
        };
        let mut sinip = sinim;
        let mut cosip = cosim;
        if self.deep_space {
            self.dpper(&mut p);
            if p.inclp < 0.0 {
                p.inclp = -p.inclp;
                p.nodep += PI;
                p.argpp -= PI;
            }
            if p.ep < 0.0 || p.ep > 1.0 {
                self.error = 3;
                return None;
            }
        }
        let Periodic {
            ep,
            inclp: xincp,
            nodep,
            argpp,
            mp,
        } = p;
        if self.deep_space {
            sinip = sin(xincp);
            cosip = cos(xincp);
            self.aycof = -0.5 * J3OJ2 * sinip;
            if (cosip + 1.0).abs() > 1.5e-12 {
                self.xlcof = (-0.25 * J3OJ2 * sinip * (3.0 + 5.0 * cosip)) / (1.0 + cosip);
            } else {
                self.xlcof = (-0.25 * J3OJ2 * sinip * (3.0 + 5.0 * cosip)) / 1.5e-12;
            }
        }
        let axnl = ep * cos(argpp);
        let mut temp = 1.0 / (am * (1.0 - ep * ep));
        let aynl = ep * sin(argpp) + temp * self.aycof;
        let xl = mp + argpp + nodep + temp * self.xlcof * axnl;
        // Kepler's equation
        let u = (xl - nodep) % TWO_PI;
        let mut eo1 = u;
        let mut tem5: f64 = 9999.9;
        let mut ktr = 1;
        let (mut sineo1, mut coseo1) = (0.0, 0.0);
        while tem5.abs() >= 1.0e-12 && ktr <= 10 {
            sineo1 = sin(eo1);
            coseo1 = cos(eo1);
            tem5 = 1.0 - coseo1 * axnl - sineo1 * aynl;
            tem5 = (u - aynl * coseo1 + axnl * sineo1 - eo1) / tem5;
            if tem5.abs() >= 0.95 {
                tem5 = if tem5 > 0.0 { 0.95 } else { -0.95 };
            }
            eo1 += tem5;
            ktr += 1;
        }
        let ecose = axnl * coseo1 + aynl * sineo1;
        let esine = axnl * sineo1 - aynl * coseo1;
        let el2 = axnl * axnl + aynl * aynl;
        let pl = am * (1.0 - el2);
        if pl < 0.0 {
            self.error = 4;
            return None;
        }
        let rl = am * (1.0 - ecose);
        let rdotl = (am.sqrt() * esine) / rl;
        let rvdotl = pl.sqrt() / rl;
        let betal = (1.0 - el2).sqrt();
        temp = esine / (1.0 + betal);
        let sinu = (am / rl) * (sineo1 - aynl - axnl * temp);
        let cosu = (am / rl) * (coseo1 - axnl + aynl * temp);
        let mut su = libm::atan2(sinu, cosu);
        let sin2u = (cosu + cosu) * sinu;
        let cos2u = 1.0 - 2.0 * sinu * sinu;
        temp = 1.0 / pl;
        let temp1 = 0.5 * J2 * temp;
        let temp2 = temp1 * temp;
        if self.deep_space {
            let cosisq = cosip * cosip;
            self.con41 = 3.0 * cosisq - 1.0;
            self.x1mth2 = 1.0 - cosisq;
            self.x7thm1 = 7.0 * cosisq - 1.0;
        }
        let mrt = rl * (1.0 - 1.5 * temp2 * betal * self.con41) + 0.5 * temp1 * self.x1mth2 * cos2u;
        if mrt < 1.0 {
            self.error = 6;
            return None;
        }
        su -= 0.25 * temp2 * self.x7thm1 * sin2u;
        let xnode = nodep + 1.5 * temp2 * cosip * sin2u;
        let xinc = xincp + 1.5 * temp2 * cosip * sinip * cos2u;
        let mvt = rdotl - (nm * temp1 * self.x1mth2 * sin2u) / xke;
        let rvdot = rvdotl + (nm * temp1 * (self.x1mth2 * cos2u + 1.5 * self.con41)) / xke;
        let sinsu = sin(su);
        let cossu = cos(su);
        let snod = sin(xnode);
        let cnod = cos(xnode);
        let sini = sin(xinc);
        let cosi = cos(xinc);
        let xmx = -snod * cosi;
        let xmy = cnod * cosi;
        let ux = xmx * sinsu + cnod * cossu;
        let uy = xmy * sinsu + snod * cossu;
        let uz = sini * sinsu;
        let vx = xmx * cossu - cnod * sinsu;
        let vy = xmy * cossu - snod * sinsu;
        let vz = sini * cossu;
        Some(State {
            position: Vec3 {
                x: mrt * ux * EARTH_RADIUS,
                y: mrt * uy * EARTH_RADIUS,
                z: mrt * uz * EARTH_RADIUS,
            },
            velocity: Vec3 {
                x: (mvt * ux + rvdot * vx) * vkmpersec,
                y: (mvt * uy + rvdot * vy) * vkmpersec,
                z: (mvt * uz + rvdot * vz) * vkmpersec,
            },
        })
    }

    /// `propagate(rec, new Date(ms))`.
    pub fn propagate(&mut self, ms: i64) -> Option<State> {
        let m = (jday_ms(ms) - self.jdsatepoch) * 1440.0;
        self.sgp4(m)
    }
}
