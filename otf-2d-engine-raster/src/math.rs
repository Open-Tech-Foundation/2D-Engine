//! Free-function spellings of `f64`'s maths, for the formula-heavy stages.
//!
//! Flattening, the Euler-spiral fit and stroking read like the derivations
//! they implement — `atan2(y, x)`, `sqrt(a * a + b * b)` — and these keep them
//! that way. Each is `f64`'s own method; nothing here changes a result.

macro_rules! unary {
    ($($name:ident),* $(,)?) => {
        $(
            #[inline]
            pub(crate) fn $name(x: f64) -> f64 {
                x.$name()
            }
        )*
    };
}

macro_rules! binary {
    ($($name:ident),* $(,)?) => {
        $(
            #[inline]
            pub(crate) fn $name(a: f64, b: f64) -> f64 {
                a.$name(b)
            }
        )*
    };
}

unary!(sqrt, cbrt, abs, sin, cos, ceil, floor);
binary!(atan2, copysign);
