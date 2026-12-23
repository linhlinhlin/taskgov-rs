//! Bounded Conformal PID heuristic + Anytime-Valid Betting e-CUSUM for OS scheduler dispatch jitter.
//!
//! Combines two online statistical latency-control mechanisms:
//! 1. **Bounded Conformal PID Heuristic** (inspired by Angelopoulos, Candès & Tibshirani,
//!    NeurIPS 2023/2024): pairs an EMA-trend scorecaster (`D`), a bounded online quantile offset
//!    (`P`), and a saturating nonlinear tangent integrator (`I`) over a fixed sliding window
//!    (`W=32`) to track tail dispatch jitter across abrupt workload shifts without integral windup.
//!    Because the error window, quantile offset, and tangent argument are explicitly bounded for
//!    real-time responsiveness, this component is an engineering heuristic rather than an
//!    unbounded-integrator asymptotic coverage theorem.
//! 2. **Anytime-Valid Nonparametric Betting e-CUSUM** (Shin, Ramdas & Rinaldo, NEJSDS 2024;
//!    Waudby-Smith & Ramdas, JRSS-B 2024): monitors normalized excess jitter
//!    `X_t = clip(y_t / B_max, 0, 1)` against the conditional calm SLA null
//!    `E[X_t | F_{t-1}] <= mu_0` (where `mu_0 = (budget_ms / B_max).clamp(0.02, 0.50)`, matching
//!    `budget_ms / B_max` exactly for all `budget_ms >= 0.4 ms`) using predictable strictly-positive
//!    betting e-values `e_t = 1 + lambda * (X_t - mu_0) > 0` satisfying `E[e_t | F_{t-1}] <= 1`
//!    without Gaussian or i.i.d. assumptions. Stopping at `M_t >= 1 / alpha_arl` yields a
//!    nonasymptotic Average Run Length lower bound `E_inf[N*] >= 1 / alpha_arl` calm ticks
//!    (an average-run-length bound, not a finite-horizon false-alarm probability).

use serde::{Deserialize, Serialize};

use crate::ring_buffer::RingBuffer;

/// Serializable status snapshot of the Conformal PID + e-CUSUM dispatch-jitter controller.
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
    /// Trend scorecast `s_hat_t` (ms) produced by the Conformal PID scorecaster.
    #[serde(default)]
    pub scorecast_ms: f64,
    /// Saturating tangent integrator term `I_t` (ms) eliminating steady-state coverage bias.
    #[serde(default)]
    pub pid_integral_ms: f64,
    /// Current anytime-valid betting e-CUSUM e-detector statistic `M_t >= 0.0`
    /// (`M_t = max(1.0, M_{t-1}) * e_t`, capped at `10_000.0`).
    #[serde(default)]
    pub e_cusum_value: f64,
    /// Nonasymptotic ARL threshold `1 / alpha_arl` (default `100.0` -> `ARL >= 100` calm ticks).
    #[serde(default)]
    pub e_cusum_threshold: f64,
    /// `true` when `e_cusum_value >= e_cusum_threshold` (anytime-valid regime-shift alarm).
    #[serde(default)]
    pub e_cusum_alarm: bool,
}

/// Online Conformal PID + Anytime-Valid Betting e-CUSUM controller for scheduler jitter.
#[derive(Debug, Clone)]
pub struct AdaptiveConformalLatency {
    window: RingBuffer<f64>,
    err_window: RingBuffer<f64>,
    sorted_scratch: Vec<f64>,
    target_alpha: f64,
    effective_alpha: f64,
    gamma: f64,
    budget_ms: f64,
    total_obs: u64,
    covered_obs: u64,
    latest_jitter_ms: f64,
    last_quantile_ms: f64,
    // Conformal PID state (scorecaster + quantile offset + saturating tangent integrator)
    ema_score_ms: f64,
    prev_ema_ms: f64,
    pid_q_offset_ms: f64,
    pid_integral_ms: f64,
    scorecast_ms: f64,
    // Anytime-valid betting e-CUSUM state (`M_t = max(1, M_{t-1}) * e_t`)
    e_cusum_value: f64,
    e_cusum_threshold: f64,
}

impl AdaptiveConformalLatency {
    /// Creates a bounded online Conformal PID + e-CUSUM tracker.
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
            err_window: RingBuffer::with_capacity(cap),
            sorted_scratch: Vec::with_capacity(cap),
            target_alpha: alpha,
            effective_alpha: alpha,
            gamma: step,
            budget_ms: budget,
            total_obs: 0,
            covered_obs: 0,
            latest_jitter_ms: 0.0,
            last_quantile_ms: 0.0,
            ema_score_ms: 0.0,
            prev_ema_ms: 0.0,
            pid_q_offset_ms: 0.0,
            pid_integral_ms: 0.0,
            scorecast_ms: 0.0,
            e_cusum_value: 1.0,
            e_cusum_threshold: 100.0,
        }
    }

    /// Standard preset: `W=32`, nominal `alpha=0.05` (`gamma=0.03`), e-CUSUM `ARL >= 100` ticks.
    pub fn with_budget_ms(budget_ms: f64) -> Self {
        Self::new(32, 0.05, 0.03, budget_ms)
    }

    pub fn set_budget_ms(&mut self, budget_ms: f64) {
        if budget_ms.is_finite() && budget_ms > 0.0 {
            self.budget_ms = budget_ms;
        }
    }

    /// Computes one exact bounded-variable betting e-value `e_t = 1 + lambda * (X_t - mu_0)`
    /// for `X_t = clip(sample_ms / B_max, 0, 1)` under the conditional calm null
    /// `E[X_t | F_{t-1}] <= mu_0` (`mu_0 = (budget_ms / B_max).clamp(0.02, 0.50)`).
    #[inline]
    pub fn betting_e_value(sample_ms: f64, budget_ms: f64) -> f64 {
        let b_max = (budget_ms * 10.0).max(20.0);
        let mu0 = (budget_ms / b_max).clamp(0.02, 0.50);
        let x_t = (sample_ms / b_max).clamp(0.0, 1.0);
        // Safe strictly-positive bet: `1 - lambda * mu0 >= 0.15 > 0` for all `x_t in [0, 1]`.
        let lambda = (0.85 / mu0).min(6.0);
        1.0 + lambda * (x_t - mu0)
    }

    /// Ingests one observed dispatch jitter sample (ms), updates Conformal PID (`P + I + D`)
    /// and the anytime-valid betting e-CUSUM detector, and returns the updated snapshot.
    pub fn observe_ms(&mut self, jitter_ms: f64) -> ConformalLatencySnapshot {
        let sample = if jitter_ms.is_finite() && jitter_ms >= 0.0 {
            jitter_ms
        } else {
            0.0
        };

        // 1. Update exact anytime-valid betting e-CUSUM (`M_t = max(1, M_{t-1}) * e_t`).
        // Capping above `10_000.0` (100x past the `100.0` alarm threshold) preserves the exact
        // `ARL >= 100` stopping-time bound while allowing crisp decay once contention subsides.
        let e_t = Self::betting_e_value(sample, self.budget_ms);
        self.e_cusum_value = (self.e_cusum_value.max(1.0) * e_t).clamp(0.0, 10_000.0);

        // 2. Score coverage against previous conformal upper bound and step Conformal PID.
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
            let signed_err = err_t - self.target_alpha;
            self.err_window.push(signed_err);

            // Adaptive alpha (bounded P quantile tracker)
            self.effective_alpha =
                (self.effective_alpha - self.gamma * signed_err).clamp(0.001, 0.35);

            // Direct residual quantile offset `P` (ms)
            let eta_ms = (self.budget_ms * 0.15).max(0.15);
            self.pid_q_offset_ms = (self.pid_q_offset_ms + eta_ms * signed_err)
                .clamp(-self.budget_ms * 2.0, self.budget_ms * 10.0);

            // Saturating nonlinear tangent integrator `I` over cumulative error
            // normalized by window capacity `W` (Angelopoulos et al. NeurIPS'23 Eq. 5),
            // preventing single-sample startup spikes while reacting super-linearly to
            // sustained miscoverage drift.
            let cum_bias =
                self.err_window.iter().sum::<f64>() / (self.err_window.capacity().max(1) as f64);
            let arg = (core::f64::consts::FRAC_PI_2 * cum_bias * 2.5).clamp(-1.42, 1.42);
            self.pid_integral_ms = (self.budget_ms * 0.45) * arg.tan();
        }

        // 3. Update trend scorecaster `D` (EMA + damped velocity).
        if self.window.is_empty() {
            self.ema_score_ms = sample;
            self.prev_ema_ms = sample;
        } else {
            self.prev_ema_ms = self.ema_score_ms;
            self.ema_score_ms = 0.35 * sample + 0.65 * self.ema_score_ms;
        }
        let velocity =
            (self.ema_score_ms - self.prev_ema_ms).clamp(-self.budget_ms, self.budget_ms * 2.0);
        self.scorecast_ms = (self.ema_score_ms + 0.35 * velocity).max(0.0);

        self.window.push(sample);
        self.latest_jitter_ms = sample;

        let emp_q = self.compute_conformal_quantile();
        let pid_bound = (self.scorecast_ms + self.pid_q_offset_ms + self.pid_integral_ms).max(0.0);
        // Take the conservative envelope of empirical sliding quantile and Conformal PID forecast
        // during regime transitions so sudden spikes react immediately while calm stays tight.
        self.last_quantile_ms = if self.window.len() >= 4 {
            emp_q.max(pid_bound)
        } else {
            emp_q
        };
        self.snapshot()
    }

    /// Returns the current Conformal PID + e-CUSUM status without mutating state.
    pub fn snapshot(&self) -> ConformalLatencySnapshot {
        let empirical_coverage = if self.total_obs > 0 {
            self.covered_obs as f64 / self.total_obs as f64
        } else {
            1.0
        };
        let e_cusum_alarm = self.e_cusum_value >= self.e_cusum_threshold;
        let pressure_exceeded =
            (self.window.len() >= 3 && self.last_quantile_ms > self.budget_ms) || e_cusum_alarm;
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
            scorecast_ms: self.scorecast_ms,
            pid_integral_ms: self.pid_integral_ms,
            e_cusum_value: self.e_cusum_value,
            e_cusum_threshold: self.e_cusum_threshold,
            e_cusum_alarm,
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
            assert!(!s.e_cusum_alarm);
        }
        // Abrupt contention burst: 12..16 ms jitter -> e-CUSUM MUST alarm within <= 4 ticks!
        let mut alarm_delay = None;
        let mut last = tracker.snapshot();
        for t in 1..=60 {
            last = tracker.observe_ms(12.0 + (t % 5) as f64);
            if last.e_cusum_alarm && alarm_delay.is_none() {
                alarm_delay = Some(t);
            }
        }
        assert!(
            alarm_delay.is_some_and(|d| d <= 4),
            "e-CUSUM must detect 12ms+ burst in <=4 ticks, got {alarm_delay:?}"
        );
        assert!(last.pressure_exceeded);
        assert!(last.conformal_upper_ms >= 10.0);
        assert!(last.samples <= 64);

        // Recovery back to calm regime after window flushes
        for _ in 0..80 {
            last = tracker.observe_ms(0.2);
        }
        assert!(!last.e_cusum_alarm);
        assert!(!last.pressure_exceeded);
        assert!(last.empirical_coverage > 0.75);
    }

    #[test]
    fn betting_e_cusum_satisfies_conditional_e_value_and_arl_bound_under_boundary_null() {
        // Worst-case boundary distribution on [0, 20ms] with E[Y] = budget_ms = 2.0ms:
        // P(Y = 20ms) = 0.10, P(Y = 0ms) = 0.90 -> exact E[e_t] = 0.90*0.40 + 0.10*6.40 = 1.00.
        let e_zero = AdaptiveConformalLatency::betting_e_value(0.0, 2.0);
        let e_max = AdaptiveConformalLatency::betting_e_value(20.0, 2.0);
        let expected_e = 0.90 * e_zero + 0.10 * e_max;
        assert!(
            (expected_e - 1.0).abs() < 1e-12,
            "Exact conditional e-value condition E[e_t | F_{{t-1}}] == 1.0 failed: {expected_e}"
        );
        assert!(e_zero > 0.0, "e_t must be strictly positive");

        // Monte-Carlo ARL check across 600 independent boundary-null streams (max horizon 1200):
        // Shin-Ramdas-Rinaldo guarantees E_inf[N*] >= 100.0 even at the adversarial boundary!
        let mut state: u64 = 0xDEAD_BEEF_CAFE_2026;
        let mut next_u01 = || -> f64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state as f64) / (u64::MAX as f64)
        };

        let trials = 600usize;
        let mut total_run_len: usize = 0;
        for _ in 0..trials {
            let mut m = 1.0f64;
            let mut n = 1200usize;
            for step in 1..=1200 {
                // Adversarial two-point worst-case boundary distribution (mean = 2.0 ms)
                let y = if next_u01() < 0.10 { 20.0 } else { 0.0 };
                m = m.max(1.0) * AdaptiveConformalLatency::betting_e_value(y, 2.0);
                if m >= 100.0 {
                    n = step;
                    break;
                }
            }
            total_run_len += n;
        }
        let emp_arl = total_run_len as f64 / trials as f64;
        assert!(
            emp_arl >= 100.0,
            "Boundary-null e-CUSUM empirical ARL must satisfy E[N*] >= 100.0, got {emp_arl:.1}"
        );
    }

    #[test]
    fn sanitizes_nan_and_negative_inputs() {
        let mut tracker = AdaptiveConformalLatency::with_budget_ms(2.0);
        let s1 = tracker.observe_ms(f64::NAN);
        let s2 = tracker.observe_ms(-5.0);
        assert_eq!(s1.latest_jitter_ms, 0.0);
        assert_eq!(s2.conformal_upper_ms, 0.0);
        assert!(s2.e_cusum_value.is_finite());
    }
}
