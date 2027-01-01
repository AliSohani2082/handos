//! Eight numbers at a time: with AVX2 where the processor has it, else with what the compiler makes of it.
#![allow(
    unsafe_code,
    reason = "a value of `Avx2` proves that the processor has the instructions its methods use"
)]

use bytemuck::{Pod, Zeroable};

pub const LANE: usize = 8;

/// Eight channels of a pixel, aligned so that reading them never touches two cache lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C, align(32))]
pub struct Lane(pub [f32; LANE]);

/// Eight numbers in half precision, which is how the models store their weights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
#[repr(C, align(16))]
pub struct HalfLane(pub [u16; LANE]);

pub trait Simd: Copy {
    type V: Copy;
    fn splat(self, x: f32) -> Self::V;
    fn load(self, from: &Lane) -> Self::V;
    fn widen(self, from: &HalfLane) -> Self::V;
    fn store(self, v: Self::V, to: &mut Lane);
    fn add(self, a: Self::V, b: Self::V) -> Self::V;
    /// `a * b + c`
    fn mul_add(self, a: Self::V, b: Self::V, c: Self::V) -> Self::V;
    fn min(self, a: Self::V, b: Self::V) -> Self::V;
    fn max(self, a: Self::V, b: Self::V) -> Self::V;
    /// `v`, but times `slope` where it is negative.
    fn lean(self, v: Self::V, slope: Self::V) -> Self::V;
}

/// For every processor. The compiler turns the loops into whatever it has.
#[derive(Clone, Copy)]
pub struct Plain;

/// A number in half precision without its sign, scaled up from where its bits lie in a whole one.
const HALF_SCALE: f32 = f32::from_bits(0x7780_0000);

pub fn widen(half: u16) -> f32 {
    let size = f32::from_bits(u32::from(half & 0x7fff) << 13) * HALF_SCALE;
    f32::from_bits(size.to_bits() | u32::from(half & 0x8000) << 16)
}

impl Simd for Plain {
    type V = [f32; LANE];

    #[inline(always)]
    fn splat(self, x: f32) -> Self::V {
        [x; LANE]
    }

    #[inline(always)]
    fn load(self, from: &Lane) -> Self::V {
        from.0
    }

    #[inline(always)]
    fn widen(self, from: &HalfLane) -> Self::V {
        from.0.map(widen)
    }

    #[inline(always)]
    fn store(self, v: Self::V, to: &mut Lane) {
        to.0 = v;
    }

    #[inline(always)]
    fn add(self, a: Self::V, b: Self::V) -> Self::V {
        std::array::from_fn(|i| a[i] + b[i])
    }

    #[inline(always)]
    fn mul_add(self, a: Self::V, b: Self::V, c: Self::V) -> Self::V {
        // Without an instruction for it, `f32::mul_add` is a slow function.
        if cfg!(any(target_feature = "fma", target_arch = "aarch64")) {
            std::array::from_fn(|i| a[i].mul_add(b[i], c[i]))
        } else {
            std::array::from_fn(|i| a[i] * b[i] + c[i])
        }
    }

    #[inline(always)]
    fn min(self, a: Self::V, b: Self::V) -> Self::V {
        std::array::from_fn(|i| if a[i] < b[i] { a[i] } else { b[i] })
    }

    #[inline(always)]
    fn max(self, a: Self::V, b: Self::V) -> Self::V {
        std::array::from_fn(|i| if a[i] > b[i] { a[i] } else { b[i] })
    }

    #[inline(always)]
    fn lean(self, v: Self::V, slope: Self::V) -> Self::V {
        std::array::from_fn(|i| if v[i] < 0.0 { v[i] * slope[i] } else { v[i] })
    }
}

#[cfg(target_arch = "x86_64")]
pub use x86::Avx2;

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    use super::{HalfLane, Lane, Simd};

    /// Only [`Avx2::detect`] makes one.
    #[derive(Clone, Copy)]
    pub struct Avx2(());

    impl Avx2 {
        pub fn detect() -> Option<Self> {
            (is_x86_feature_detected!("avx2")
                && is_x86_feature_detected!("fma")
                && is_x86_feature_detected!("f16c"))
            .then_some(Self(()))
        }
    }

    // SAFETY, for all of these: a value of this type exists only where the processor has the instructions,
    // and the references are to eight numbers each.
    impl Simd for Avx2 {
        type V = __m256;

        #[inline(always)]
        fn splat(self, x: f32) -> __m256 {
            unsafe { _mm256_set1_ps(x) }
        }

        #[inline(always)]
        fn load(self, from: &Lane) -> __m256 {
            unsafe { _mm256_load_ps(from.0.as_ptr()) }
        }

        #[inline(always)]
        fn widen(self, from: &HalfLane) -> __m256 {
            unsafe { _mm256_cvtph_ps(_mm_load_si128(from.0.as_ptr().cast())) }
        }

        #[inline(always)]
        fn store(self, v: __m256, to: &mut Lane) {
            unsafe { _mm256_store_ps(to.0.as_mut_ptr(), v) }
        }

        #[inline(always)]
        fn add(self, a: __m256, b: __m256) -> __m256 {
            unsafe { _mm256_add_ps(a, b) }
        }

        #[inline(always)]
        fn mul_add(self, a: __m256, b: __m256, c: __m256) -> __m256 {
            unsafe { _mm256_fmadd_ps(a, b, c) }
        }

        #[inline(always)]
        fn min(self, a: __m256, b: __m256) -> __m256 {
            unsafe { _mm256_min_ps(a, b) }
        }

        #[inline(always)]
        fn max(self, a: __m256, b: __m256) -> __m256 {
            unsafe { _mm256_max_ps(a, b) }
        }

        #[inline(always)]
        fn lean(self, v: __m256, slope: __m256) -> __m256 {
            // Takes the second number where the sign bit of the third is set.
            unsafe { _mm256_blendv_ps(v, _mm256_mul_ps(v, slope), v) }
        }
    }
}
