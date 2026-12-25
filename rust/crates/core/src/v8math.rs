//! The `Math` functions of V8 that Rust's (and the `libm` crate's) do not match to the last bit, ported from the
//! fdlibm code V8 carries, so a scan's analysis comes out with the same doubles. Measured against Node 24: `atan2` and
//! `exp` of the `libm` crate agree on every one of 300,000 inputs; its `sin`, `cos`, `log` and `log10` differ in the
//! last bit for up to one input in ten, so those are here (shared by the scan analysis, `geo` and `perf`). `**` with a fraction is the platform's `pow` (as in V8), and
//! `Math.hypot` is V8's own summation, not C's.

// the constants are written as fdlibm writes them
#![allow(clippy::excessive_precision, clippy::approx_constant)]

pub use libm::{atan2, exp};

/// `10 ** x` (the C library's `pow`, which V8 calls too).
pub fn pow10(x: f64) -> f64 {
    10f64.powf(x)
}

/// `Math.hypot(a, b)`.
pub fn hypot(a: f64, b: f64) -> f64 {
    let (a, b) = (a.abs(), b.abs());
    if a == f64::INFINITY || b == f64::INFINITY {
        return f64::INFINITY;
    }
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    let max = a.max(b);
    if max == 0.0 {
        return 0.0;
    }
    let (mut sum, mut lost) = (0.0f64, 0.0f64);
    for v in [a, b] {
        let n = v / max;
        let summand = n * n - lost;
        let next = sum + summand;
        lost = (next - sum) - summand;
        sum = next;
    }
    sum.sqrt() * max
}

fn high(x: f64) -> i32 {
    (x.to_bits() >> 32) as u32 as i32
}
fn with_high(x: f64, h: i32) -> f64 {
    f64::from_bits((u64::from(h as u32) << 32) | (x.to_bits() & 0xffff_ffff))
}

const TWO54: f64 = 1.801_439_850_948_198_4e16;

/// `Math.log`.
pub fn log(x: f64) -> f64 {
    const LN2_HI: f64 = 6.931_471_803_691_238_164_90e-01;
    const LN2_LO: f64 = 1.908_214_929_270_587_700_02e-10;
    const LG: [f64; 7] = [
        6.666666666666735130e-01,
        3.999999999940941908e-01,
        2.857142874366239149e-01,
        2.222219843214978396e-01,
        1.818357216161805012e-01,
        1.531383769920937332e-01,
        1.479819860511658591e-01,
    ];
    let mut x = x;
    let mut hx = high(x);
    let lx = x.to_bits() as u32;
    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        if ((hx & 0x7fff_ffff) as u32 | lx) == 0 {
            return f64::NEG_INFINITY;
        }
        if hx < 0 {
            return f64::NAN;
        }
        k -= 54;
        x *= TWO54;
        hx = high(x);
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x95f64) & 0x10_0000;
    x = with_high(x, hx | (i ^ 0x3ff0_0000));
    k += i >> 20;
    let f = x - 1.0;
    let dk = f64::from(k);
    if (0x000f_ffff & (2 + hx)) < 3 {
        if f == 0.0 {
            return if k == 0 {
                0.0
            } else {
                dk * LN2_HI + dk * LN2_LO
            };
        }
        let r = f * f * (0.5 - 0.333_333_333_333_333_33 * f);
        return if k == 0 {
            f - r
        } else {
            dk * LN2_HI - ((r - dk * LN2_LO) - f)
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let mut i = hx - 0x6147a;
    let w = z * z;
    let j = 0x6b851 - hx;
    let t1 = w * (LG[1] + w * (LG[3] + w * LG[5]));
    let t2 = z * (LG[0] + w * (LG[2] + w * (LG[4] + w * LG[6])));
    i |= j;
    let r = t2 + t1;
    if i > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            f - (hfsq - s * (hfsq + r))
        } else {
            dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - r)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

/// `Math.log10`.
pub fn log10(x: f64) -> f64 {
    const IVLN10: f64 = 4.342_944_819_032_518_166_68e-01;
    const LOG10_2HI: f64 = 3.010_299_956_636_117_713_06e-01;
    const LOG10_2LO: f64 = 3.694_239_077_158_930_813_26e-13;
    let mut x = x;
    let mut hx = high(x);
    let mut lx = x.to_bits() as u32;
    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        if ((hx & 0x7fff_ffff) as u32 | lx) == 0 {
            return f64::NEG_INFINITY;
        }
        if hx < 0 {
            return f64::NAN;
        }
        k -= 54;
        x *= TWO54;
        hx = high(x);
        lx = x.to_bits() as u32;
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    if hx == 0x3ff0_0000 && lx == 0 {
        return 0.0;
    }
    k += (hx >> 20) - 1023;
    let i = ((k as u32) >> 31) as i32;
    hx = (hx & 0x000f_ffff) | ((0x3ff - i) << 20);
    let y = f64::from(k + i);
    x = f64::from_bits((u64::from(hx as u32) << 32) | u64::from(lx));
    let z = y * LOG10_2LO + IVLN10 * log(x);
    z + y * LOG10_2HI
}

fn kernel_cos(x: f64, y: f64) -> f64 {
    const C: [f64; 6] = [
        4.16666666666666019037e-02,
        -1.38888888888741095749e-03,
        2.48015872894767294178e-05,
        -2.75573143513906633035e-07,
        2.08757232129817482790e-09,
        -1.13596475577881948265e-11,
    ];
    let ix = high(x) & 0x7fff_ffff;
    if ix < 0x3e40_0000 {
        return 1.0;
    }
    let z = x * x;
    let r = z * (C[0] + z * (C[1] + z * (C[2] + z * (C[3] + z * (C[4] + z * C[5])))));
    if ix < 0x3fd3_3333 {
        return 1.0 - (0.5 * z - (z * r - x * y));
    }
    let qx = if ix > 0x3fe9_0000 {
        0.28125
    } else {
        f64::from_bits(u64::from((ix - 0x0020_0000) as u32) << 32)
    };
    let hz = 0.5 * z - qx;
    let a = 1.0 - qx;
    a - (hz - (z * r - x * y))
}

fn kernel_sin(x: f64, y: f64, tail: bool) -> f64 {
    const S: [f64; 6] = [
        -1.66666666666666324348e-01,
        8.33333333332248946124e-03,
        -1.98412698298579493134e-04,
        2.75573137070700676789e-06,
        -2.50507602534068634195e-08,
        1.58969099521155010221e-10,
    ];
    let ix = high(x) & 0x7fff_ffff;
    if ix < 0x3e40_0000 {
        return x;
    }
    let z = x * x;
    let v = z * x;
    let r = S[1] + z * (S[2] + z * (S[3] + z * (S[4] + z * S[5])));
    if tail {
        x - ((z * (0.5 * y - v * r) - y) - v * S[0])
    } else {
        x + v * (S[0] + z * r)
    }
}

/// x = n * pi/2 + (y0 + y1), for |x| up to 2^19 * pi/2 (far past any angle a sweep makes); None past that.
fn rem_pio2(x: f64) -> Option<(i32, f64, f64)> {
    const INVPIO2: f64 = 6.36619772367581382433e-01;
    const P1: f64 = 1.57079632673412561417e+00;
    const P1T: f64 = 6.07710050650619224932e-11;
    const P2: f64 = 6.07710050630396597660e-11;
    const P2T: f64 = 2.02226624879595063154e-21;
    const P3: f64 = 2.02226624871116645580e-21;
    const P3T: f64 = 8.47842766036889956997e-32;
    let hx = high(x);
    let ix = hx & 0x7fff_ffff;
    if ix < 0x4002_d97c {
        let sign = if hx > 0 { 1.0 } else { -1.0 };
        let mut z = x - sign * P1;
        let (y0, y1) = if ix != 0x3ff9_21fb {
            let y0 = z - sign * P1T;
            (y0, (z - y0) - sign * P1T)
        } else {
            z -= sign * P2;
            let y0 = z - sign * P2T;
            (y0, (z - y0) - sign * P2T)
        };
        return Some((if hx > 0 { 1 } else { -1 }, y0, y1));
    }
    if ix > 0x4139_21fb {
        return None;
    }
    let mut t = x.abs();
    let n = (t * INVPIO2 + 0.5) as i32;
    let f = f64::from(n);
    let mut r = t - f * P1;
    let mut w = f * P1T;
    let mut y0 = r - w;
    // near a multiple of pi/2 the first 33 bits of pi/2 are not enough
    if !(n < 32 && ix != high(f * std::f64::consts::FRAC_PI_2)) {
        let j = ix >> 20;
        let mut i = j - ((high(y0) >> 20) & 0x7ff);
        if i > 16 {
            t = r;
            w = f * P2;
            r = t - w;
            w = f * P2T - ((t - r) - w);
            y0 = r - w;
            i = j - ((high(y0) >> 20) & 0x7ff);
            if i > 49 {
                t = r;
                w = f * P3;
                r = t - w;
                w = f * P3T - ((t - r) - w);
                y0 = r - w;
            }
        }
    }
    let y1 = (r - y0) - w;
    Some(if hx < 0 { (-n, -y0, -y1) } else { (n, y0, y1) })
}

/// `Math.cos`.
pub fn cos(x: f64) -> f64 {
    let ix = high(x) & 0x7fff_ffff;
    if ix <= 0x3fe9_21fb {
        return kernel_cos(x, 0.0);
    }
    if ix >= 0x7ff0_0000 {
        return f64::NAN;
    }
    let Some((n, y0, y1)) = rem_pio2(x) else {
        return libm::cos(x);
    };
    match n & 3 {
        0 => kernel_cos(y0, y1),
        1 => -kernel_sin(y0, y1, true),
        2 => -kernel_cos(y0, y1),
        _ => kernel_sin(y0, y1, true),
    }
}

/// `Math.sin`.
pub fn sin(x: f64) -> f64 {
    let ix = high(x) & 0x7fff_ffff;
    if ix <= 0x3fe9_21fb {
        return kernel_sin(x, 0.0, false);
    }
    if ix >= 0x7ff0_0000 {
        return f64::NAN;
    }
    let Some((n, y0, y1)) = rem_pio2(x) else {
        return libm::sin(x);
    };
    match n & 3 {
        0 => kernel_sin(y0, y1, true),
        1 => kernel_cos(y0, y1),
        2 => -kernel_sin(y0, y1, true),
        _ => -kernel_cos(y0, y1),
    }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    /// Values as Node 24 prints them (bit patterns).
    #[test]
    fn the_same_bits_as_v8() {
        let one = |f: fn(f64) -> f64, cases: &[(u64, u64)]| {
            for &(x, y) in cases {
                assert_eq!(f(f64::from_bits(x)).to_bits(), y, "of {x:#x}");
            }
        };
        one(super::sin, &[(0x3fe0000000000000, 0x3fdeaee8744b05f0), (0x3ff3333333333333, 0x3fedd343a21a55c4), (0x4004000000000000, 0x3fe326af0dcfcab0), (0xc01d000000000000, 0xbfea56adb62a27b9), (0x408f440000000000, 0x3fefd948c50a7a0d), (0x40d387d000000000, 0xbfc071ec4f18b189), (0xbfeccccccccccccd, 0xbfe91103985da841), (0x3ff921fb54442d18, 0x3ff0000000000000)]);
        one(super::cos, &[(0x3fe0000000000000, 0x3fec1528065b7d50), (0x3fe947ae147ae148, 0x3fe685e69c8569af), (0x3ff3333333333333, 0x3fd730de943b79d4), (0x4004000000000000, 0xbfe9a2f7ef858b7d), (0xc01d000000000000, 0x3fe22c6f50dc3fbe), (0x408f440000000000, 0x3fb8dbff75eb664f), (0x40d387d000000000, 0x3fefbc1bec32faa7), (0x4012d97c7f3321d2, 0xbcaa79394c9e8a0a)]);
        one(super::log, &[(0x3fb999999999999a, 0xc0026bb1bbb55515), (0x3fe0000000000000, 0xbfe62e42fefa39ef), (0x3ff000001ad7f29b, 0x3e7ad7f2847b6492), (0x401c666666666666, 0x3fff5c8c5928b0f9), (0x406250a3d70a3d71, 0x4013f2da943cba70), (0x4091080000000000, 0x401bf9c990dbff91), (0x3e112e0be826d695, 0xc034b927f32bffb8), (0x4008000000000000, 0x3ff193ea7aad030a)]);
        one(super::log10, &[(0x3fb999999999999a, 0xbff0000000000000), (0x3fe0000000000000, 0xbfd34413509f79ff), (0x4000000000000000, 0x3fd34413509f79ff), (0x401c666666666666, 0x3feb3d82260640a6), (0x406250a3d70a3d71, 0x400153c1c25766f6), (0x3eb0c6f7a0b5ed8d, 0xc018000000000000), (0x3feff7ced916872b, 0xbf3c79e5dbf022b6), (0x404b800000000000, 0x3ffbd8868c28e6ef)]);
        for (a, b, y) in [(0x4008000000000000, 0x4010666666666666, 0x401452486705a91a), (0x3fb999999999999a, 0x3fe6666666666666, 0x3fe6a09e667f3bcd), (0x3f50624dd2f1a9fc, 0x3feff7ced916872b, 0x3feff7cfe5cac698), (0xbfd51eb851eb851f, 0x3fcae147ae147ae1, 0x3fd908a300e52f06u64)] {
            assert_eq!(super::hypot(f64::from_bits(a), f64::from_bits(b)).to_bits(), y);
        }
    }
}
