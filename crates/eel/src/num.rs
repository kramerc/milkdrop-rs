//! Numeric helpers that reproduce the x87 behaviour of the original NS-EEL2 code generator.
//!
//! The original JIT ran with the x87 rounding mode set to "truncate" and used `fistp` for every
//! float→int conversion. `fistp` stores the "integer indefinite" value (the most negative integer)
//! for NaN and out-of-range inputs, which these helpers reproduce.

/// `NSEEL_CLOSEFACTOR`: the tolerance used for truthiness and `==`.
pub const CLOSE_FACTOR: f64 = 0.00001;

/// Truthiness as computed by `fabs; fcomp [closefact]; test C0`.
///
/// C0 is set when `|x| < 1e-5` *or* the comparison is unordered (NaN), so NaN is false and
/// `|x| == 1e-5` is true.
#[inline]
pub fn truthy(x: f64) -> bool {
    x.abs() >= CLOSE_FACTOR
}

/// Truncating conversion to i32 with x87 `fistp dword` overflow semantics.
#[inline]
pub fn fist32(x: f64) -> i32 {
    let t = x.trunc();
    if (-2_147_483_648.0..=2_147_483_647.0).contains(&t) {
        t as i32
    } else {
        i32::MIN
    }
}

/// Truncating conversion to i64 with x87 `fistp qword` overflow semantics.
#[inline]
pub fn fist64(x: f64) -> i64 {
    let t = x.trunc();
    // 2^63 is exactly representable; anything >= it (or NaN) is out of range.
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&t) {
        t as i64
    } else {
        i64::MIN
    }
}

/// Value stored by `=`: denormals, zeros, infinities and NaNs all become +0.0
/// (the original checks for an all-zero or all-one exponent).
#[inline]
pub fn sanitize(x: f64) -> f64 {
    let exp = (x.to_bits() >> 52) & 0x7ff;
    if exp == 0 || exp == 0x7ff { 0.0 } else { x }
}

/// `%`: both operands are made absolute, converted to 32-bit ints, divided unsigned; the
/// remainder is reloaded as a *signed* 32-bit int. Division by zero yields 0.
#[inline]
pub fn eel_mod(a: f64, b: f64) -> f64 {
    let divisor = fist32(b.abs()) as u32;
    if divisor == 0 {
        return 0.0;
    }
    let dividend = fist32(a.abs()) as u32;
    ((dividend % divisor) as i32) as f64
}

#[inline]
pub fn eel_or(a: f64, b: f64) -> f64 {
    (fist64(a) | fist64(b)) as f64
}

#[inline]
pub fn eel_and(a: f64, b: f64) -> f64 {
    (fist64(a) & fist64(b)) as f64
}

/// Convert to f32 rounding toward zero (`fst dword` under the truncating rounding mode).
#[inline]
fn to_f32_trunc(x: f64) -> f32 {
    let f = x as f32; // round-to-nearest
    if f.is_finite() && (f as f64).abs() > x.abs() {
        // Step one ulp toward zero.
        f32::from_bits(f.to_bits() - 1)
    } else if f.is_infinite() && x.is_finite() {
        f32::MAX.copysign(f)
    } else {
        f
    }
}

/// `invsqrt`: the classic 0x5f3759df approximation with one Newton step, as emitted by the
/// original code generator (intermediate products in extended precision, approximated here
/// with f64).
#[inline]
pub fn invsqrt(x: f64) -> f64 {
    let bits = to_f32_trunc(x).to_bits() as i32;
    let y = f32::from_bits((0x5f37_59df_i32.wrapping_sub(bits >> 1)) as u32) as f64;
    (x * -0.5 * y * y + 1.5) * y
}

/// `sign`: returns `None` for ±0 (the original passes the argument through unchanged),
/// otherwise ±1 from the sign bit (so NaN yields ±1 too).
#[inline]
pub fn sign(x: f64) -> Option<f64> {
    let bits = x.to_bits();
    if bits & 0x7fff_ffff_ffff_ffff == 0 {
        None
    } else if bits >> 63 != 0 {
        Some(-1.0)
    } else {
        Some(1.0)
    }
}

pub fn sigmoid(x: f64, constraint: f64) -> f64 {
    let t = 1.0 + (-x * constraint).exp();
    if t.abs() > CLOSE_FACTOR { 1.0 / t } else { 0.0 }
}

#[inline]
pub fn bool_f(b: bool) -> f64 {
    if b { 1.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthiness() {
        assert!(!truthy(0.0));
        assert!(!truthy(0.000_009));
        assert!(truthy(0.00001));
        assert!(truthy(-1.0));
        assert!(!truthy(f64::NAN));
        assert!(truthy(f64::INFINITY));
    }

    #[test]
    fn fist_overflow() {
        assert_eq!(fist32(1.9), 1);
        assert_eq!(fist32(-1.9), -1);
        assert_eq!(fist32(3e9), i32::MIN);
        assert_eq!(fist32(f64::NAN), i32::MIN);
        assert_eq!(fist64(f64::INFINITY), i64::MIN);
        assert_eq!(fist64(-5.5), -5);
    }

    #[test]
    fn modulo() {
        assert_eq!(eel_mod(7.0, 3.0), 1.0);
        assert_eq!(eel_mod(-7.0, 3.0), 1.0);
        assert_eq!(eel_mod(7.9, 3.9), 1.0);
        assert_eq!(eel_mod(5.0, 0.0), 0.0);
        assert_eq!(eel_mod(5.0, 0.5), 0.0);
    }

    #[test]
    fn sanitize_assign() {
        assert_eq!(sanitize(f64::NAN), 0.0);
        assert_eq!(sanitize(f64::INFINITY), 0.0);
        assert_eq!(sanitize(1e-310), 0.0);
        assert_eq!(sanitize(-0.0).to_bits(), 0);
        assert_eq!(sanitize(2.5), 2.5);
    }

    #[test]
    fn invsqrt_close() {
        for &x in &[0.25, 1.0, 2.0, 100.0, 12345.0] {
            let want = 1.0 / f64::sqrt(x);
            assert!((invsqrt(x) - want).abs() / want < 0.002, "{x}");
        }
    }

    #[test]
    fn sign_passthrough() {
        assert_eq!(sign(0.0), None);
        assert_eq!(sign(-0.0), None);
        assert_eq!(sign(-3.0), Some(-1.0));
        assert_eq!(sign(1e-300), Some(1.0));
    }
}
