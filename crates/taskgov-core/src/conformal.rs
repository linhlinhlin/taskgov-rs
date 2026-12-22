//! Empirical ACI-inspired adaptive quantile controller for OS scheduler dispatch jitter.
//!
//! Uses an online quantile recursion inspired by Gibbs & Candès (2021) over a fixed-capacity
//! ring buffer (`W=32`) with bounded projection (`effective_alpha in [0.001, 0.35]`) and
//! finite-sample maximum clamping (`idx = min(rank - 1, n - 1)`). Note: because `effective_alpha`
//! is projected and the window is finite, this is an adaptive empirical controller rather than an
//! unbounded-drift theoretical coverage proof.

use serde::{Deserialize, Serialize};

use crate::ring_buffer::RingBuffer;

/// Serializable status snapshot of the online conformal dispatch-jitter controller.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ConformalLatencySnapshot {
    pub samples: usize,
    pub window_capacity: usize,
    pub latest_jitter_ms: f64,
    pub conformal_upper_ms: f64,
    pub target_alpha: f64,
    pub effective_alpha: f64,
    pub empirical_coverage: f64,
    pub budget_ms: f64,
    pub pressure_exceeded: bool,
}

/// Online Adaptive Conformal Inference (ACI) quantile estimator for scheduler jitter.
#[derive(Debug, Clone)]
pub struct AdaptiveConformalLatency {
    window: RingBuffer<f64>,
    sorted_scratch: Vec<f64>,
    target_alpha: f64,
    effective_alpha: f64,
    gamma: f64,
    budget_ms: f64,
    total_obs: u64,
    covered_obs: u64,
    latest_jitter_ms: f64,
    last_quantile_ms: f64,
}

impl AdaptiveConformalLatency {
    /// Creates a bounded online conformal tracker.
    ///
    /// - `window_capacity`: sliding calibration window length `W` (clamped to `[16, 1024]`).
    /// - `target_alpha`: target miscoverage rate (e.g. `0.05` for 95% upper bound).
    /// - `gamma`: ACI step size (e.g. `0.02`).
    /// - `budget_ms`: interactive dispatch-jitter SLA threshold (e.g. `2.0` ms).
    pub fn new(window_capacity: usize, target_alpha: f64, gamma: f64, budget_ms: f64) -> Self {
        let cap = window_capacity.clamp(16, 1024);
        let alpha = if target_alpha.is_finite() {
            target_alpha.clamp(0.005, 0.25)
        } else {
            0.05
        };
        let step = if gamma.is_finite() {
            gamma.clamp(0.001, 0.15)
        } else {
            0.02
        };
        let budget = if budget_ms.is_finite() && budget_ms > 0.0 {
            budget_ms
        } else {
            2.0
        };
        Self {
            window: RingBuffer::with_capacity(cap),
            sorted_scratch: Vec::with_capacity(cap),
            target_alpha: alpha,
            effective_alpha: alpha,
            gamma: step,
            budget_ms: budget,
            total_obs: 0,
            covered_obs: 0,
            latest_jitter_ms: 0.0,
            last_quantile_ms: 0.0,
        }
    }

    /// Standard preset: `W=32`, 95% conformal upper bound (`alpha=0.05`), `gamma=0.03`.
    pub fn with_budget_ms(budget_ms: f64) -> Self {
        Self::new(32, 0.05, 0.03, budget_ms)
    }

    pub fn set_budget_ms(&mut self, budget_ms: f64) {
        if budget_ms.is_finite() && budget_ms > 0.0 {
            self.budget_ms = budget_ms;
        }
    }

    /// Ingests one observed dispatch jitter sample (in milliseconds), evaluates coverage
    /// against the previous conformal upper bound, updates `effective_alpha` via ACI,
    /// and returns the updated [`ConformalLatencySnapshot`].
    pub fn observe_ms(&mut self, jitter_ms: f64) -> ConformalLatencySnapshot {
        let sample = if jitter_ms.is_finite() && jitter_ms >= 0.0 {
            jitter_ms
        } else {
            0.0
        };

        // Score against previous conformal upper bound once at least 4 calibration points exist.
        if self.window.len() >= 4 {
            let err_t = if sample > self.last_quantile_ms {
                1.0
            } else {
                0.0
            };
            self.total_obs += 1;
            if err_t == 0.0 {
                self.covered_obs += 1;
            }
            self.effective_alpha =
                (self.effective_alpha + self.gamma * (self.target_alpha - err_t))
                    .clamp(0.001, 0.35);
        }

        self.window.push(sample);
        self.latest_jitter_ms = sample;
        self.last_quantile_ms = self.compute_conformal_quantile();
        self.snapshot()
    }

    /// Returns the current conformal status without mutating state.
    pub fn snapshot(&self) -> ConformalLatencySnapshot {
        let empirical_coverage = if self.total_obs > 0 {
            self.covered_obs as f64 / self.total_obs as f64
        } else {
            1.0
        };
        let pressure_exceeded =
            self.window.len() >= 3 && self.last_quantile_ms > self.budget_ms;
        ConformalLatencySnapshot {
            samples: self.window.len(),
            window_capacity: self.window.capacity(),
            latest_jitter_ms: self.latest_jitter_ms,
            conformal_upper_ms: self.last_quantile_ms,
            target_alpha: self.target_alpha,
            effective_alpha: self.effective_alpha,
            empirical_coverage,
            budget_ms: self.budget_ms,
            pressure_exceeded,
        }
    }

    fn compute_conformal_quantile(&mut self) -> f64 {
        let n = self.window.len();
        if n == 0 {
            return 0.0;
        }
        self.sorted_scratch.clear();
        self.sorted_scratch.extend(self.window.iter().copied());
        self.sorted_scratch.sort_by(f64::total_cmp);

        // Finite-sample conformal rank: ceil((n + 1) * (1 - alpha_t)), 1-indexed.
        let level = (1.0 - self.effective_alpha).clamp(0.0, 1.0);
        let rank_1based = (((n + 1) as f64) * level).ceil() as usize;
        let idx = rank_1based.saturating_sub(1).min(n - 1);
        self.sorted_scratch[idx]
    }
}

#[cfg(test)]
mod tests {
    use super::AdaptiveConformalLatency;

    #[test]
    fn aci_tracks_regime_shift_and_maintains_bounded_coverage() {
        let mut tracker = AdaptiveConformalLatency::new(64, 0.05, 0.03, 2.0);
        // Calm regime: ~0.2 ms jitter
        for i in 0..40 {
            let s = tracker.observe_ms(0.15 + (i % 5) as f64 * 0.04);
            assert!(s.conformal_upper_ms < 2.0);
            assert!(!s.pressure_exceeded);
        }
        // Contention burst: 5.0..9.0 ms jitter
        let mut last = tracker.snapshot();
        for i in 0..60 {
            last = tracker.observe_ms(5.0 + (i % 5) as f64);
        }
        assert!(last.pressure_exceeded);
        assert!(last.conformal_upper_ms >= 5.0);
        assert!(last.samples <= 64);

        // Recovery back to calm regime after window flushes
        for _ in 0..80 {
            last = tracker.observe_ms(0.2);
        }
        assert!(!last.pressure_exceeded);
        assert!(last.empirical_coverage > 0.75);
    }

    #[test]
    fn sanitizes_nan_and_negative_inputs() {
        let mut tracker = AdaptiveConformalLatency::with_budget_ms(2.0);
        let s1 = tracker.observe_ms(f64::NAN);
        let s2 = tracker.observe_ms(-5.0);
        assert_eq!(s1.latest_jitter_ms, 0.0);
        assert_eq!(s2.conformal_upper_ms, 0.0);
    }
}
