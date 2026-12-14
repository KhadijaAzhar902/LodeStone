use serde::{Deserialize, Serialize};

/// How vectors are compared.
///
/// Internally every metric is turned into a *distance* where lower is closer, so the index
/// only ever minimises. Results report a *score* where higher is always better: cosine
/// similarity, dot product, or the negative Euclidean distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    /// Cosine similarity. Vectors are normalised when stored, so it costs one dot product.
    Cosine,
    /// Inner product, for embeddings trained for it.
    Dot,
    /// Euclidean distance.
    L2,
}

impl Metric {
    /// Distance between two stored (already prepared) vectors: lower is closer.
    #[inline]
    pub fn distance(self, a: &[f32], b: &[f32]) -> f32 {
        match self {
            Metric::Cosine => 1.0 - dot(a, b),
            Metric::Dot => -dot(a, b),
            Metric::L2 => l2_squared(a, b),
        }
    }

    /// Converts an internal distance into the score reported to clients.
    #[inline]
    pub fn score(self, distance: f32) -> f32 {
        match self {
            Metric::Cosine => 1.0 - distance,
            Metric::Dot => -distance,
            Metric::L2 => -distance.max(0.0).sqrt(),
        }
    }

    /// Prepares a vector for storage or as a query: cosine vectors are normalised.
    /// Returns `false` when that is impossible (a zero vector with cosine).
    pub fn prepare(self, v: &mut [f32]) -> bool {
        if self != Metric::Cosine {
            return true;
        }
        let norm = dot(v, v).sqrt();
        if norm == 0.0 || !norm.is_finite() {
            return false;
        }
        for x in v.iter_mut() {
            *x /= norm;
        }
        true
    }
}

/// Dot product. Eight independent accumulators let the compiler vectorise the loop.
#[inline]
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = [0.0f32; 8];
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]) + tail
}

/// Squared Euclidean distance.
#[inline]
pub fn l2_squared(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = [0.0f32; 8];
    let ca = a.chunks_exact(8);
    let cb = b.chunks_exact(8);
    let tail: f32 = ca.remainder().iter().zip(cb.remainder()).map(|(x, y)| (x - y) * (x - y)).sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            let d = x[i] - y[i];
            acc[i] += d * d;
        }
    }
    (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]) + tail
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn unrolled_matches_naive_for_every_length() {
        for len in 0..40 {
            let a: Vec<f32> = (0..len).map(|i| (i as f32 * 0.37).sin()).collect();
            let b: Vec<f32> = (0..len).map(|i| (i as f32 * 0.11).cos()).collect();
            assert!((dot(&a, &b) - naive_dot(&a, &b)).abs() < 1e-4, "len {len}");
            let l2: f32 = a.iter().zip(&b).map(|(x, y)| (x - y) * (x - y)).sum();
            assert!((l2_squared(&a, &b) - l2).abs() < 1e-4, "len {len}");
        }
    }

    #[test]
    fn scores_are_higher_for_closer_vectors() {
        let q = [1.0, 0.0];
        let near = [0.9, 0.1];
        let far = [-1.0, 0.0];
        for m in [Metric::Cosine, Metric::Dot, Metric::L2] {
            let (mut q, mut near, mut far) = (q, near, far);
            assert!(m.prepare(&mut q) && m.prepare(&mut near) && m.prepare(&mut far));
            let s_near = m.score(m.distance(&q, &near));
            let s_far = m.score(m.distance(&q, &far));
            assert!(s_near > s_far, "{m:?}");
        }
    }

    #[test]
    fn cosine_normalises_and_rejects_zero() {
        let mut v = [3.0, 4.0];
        assert!(Metric::Cosine.prepare(&mut v));
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        let mut z = [0.0, 0.0];
        assert!(!Metric::Cosine.prepare(&mut z));
        assert!(Metric::L2.prepare(&mut z));
    }

    #[test]
    fn l2_score_is_negative_euclidean_distance() {
        let d = Metric::L2.distance(&[0.0, 0.0], &[3.0, 4.0]);
        assert_eq!(Metric::L2.score(d), -5.0);
    }
}
