//! Exact closed-form damped harmonic oscillator (`Spring1D`) for physical UI motion
//! (`#![forbid(unsafe_code)]`).
//!
//! Solves `x'' + 2 * zeta * w0 * x' + w0^2 * (x - target) = 0` analytically across all three
//! damping regimes (underdamped, critically damped, overdamped). Unlike Euler integration, the
//! closed-form solution is unconditionally stable for any `dt`, preserves velocity on mid-flight
//! target interruption, and snaps cleanly to exact equilibrium so the GUI loop returns to idle
//! sleep (0% extra steady-state CPU).

use std::f64::consts::TAU;

/// Physical parameters for a 1D spring specified via Apple SwiftUI / Motion `(response, damping_ratio)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringConfig {
    /// Characteristic period in seconds (`> 0.01`). Lower = snappier response.
    pub response: f64,
    /// Damping ratio `zeta`: `< 1.0` underdamped, `1.0` critically damped, `> 1.0` overdamped.
    pub damping_ratio: f64,
    /// Equilibrium position threshold.
    pub pos_eps: f64,
    /// Equilibrium velocity threshold.
    pub vel_eps: f64,
}

impl SpringConfig {
    /// Tactile pill / navigation indicator glide: crisp, zero ringing (`response = 0.24s, zeta = 0.92`).
    pub const SNAPPY: Self = Self {
        response: 0.24,
        damping_ratio: 0.92,
        pos_eps: 0.15,
        vel_eps: 0.8,
    };

    /// Calm modal / sheet / bar motion: critically damped, zero overshoot (`response = 0.30s, zeta = 1.0`).
    pub const CALM: Self = Self {
        response: 0.30,
        damping_ratio: 1.0,
        pos_eps: 0.002,
        vel_eps: 0.01,
    };

    /// Hover highlight blend (`0.0..=1.0`, critically damped, fast tactile release).
    pub const HOVER: Self = Self {
        response: 0.16,
        damping_ratio: 1.0,
        pos_eps: 0.01,
        vel_eps: 0.05,
    };
}

/// Stateful 1D analytical damped spring with velocity-preserving interruption.
#[derive(Debug, Clone, Copy)]
pub struct Spring1D {
    position: f64,
    velocity: f64,
    target: f64,
    config: SpringConfig,
}

impl Spring1D {
    /// Creates a spring resting at `initial` (sanitizing non-finite inputs to `0.0`).
    pub fn settled(initial: f64, config: SpringConfig) -> Self {
        let init = if initial.is_finite() { initial } else { 0.0 };
        Self {
            position: init,
            velocity: 0.0,
            target: init,
            config,
        }
    }

    #[inline]
    pub const fn value(&self) -> f64 {
        self.position
    }

    #[cfg(test)]
    #[inline]
    pub const fn target(&self) -> f64 {
        self.target
    }

    #[cfg(test)]
    #[inline]
    pub const fn velocity(&self) -> f64 {
        self.velocity
    }

    /// Snaps immediately to `value` with zero velocity (ignores non-finite inputs safely).
    pub fn snap(&mut self, value: f64) {
        if value.is_finite() {
            self.position = value;
            self.target = value;
            self.velocity = 0.0;
        }
    }

    /// Updates the spring target while preserving current position and momentum (`C^1` interruption).
    pub fn set_target(&mut self, target: f64) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Returns `true` when both displacement and velocity are inside equilibrium thresholds.
    #[inline]
    pub fn is_settled(&self) -> bool {
        if !self.position.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            return true;
        }
        let pos_eps = if self.config.pos_eps.is_finite() {
            self.config.pos_eps.max(1e-9)
        } else {
            1e-3
        };
        let vel_eps = if self.config.vel_eps.is_finite() {
            self.config.vel_eps.max(1e-9)
        } else {
            1e-3
        };
        (self.position - self.target).abs() <= pos_eps && self.velocity.abs() <= vel_eps
    }

    /// Advances the spring analytically by `dt_secs` (`>= 0`). Returns `true` if still moving.
    pub fn advance(&mut self, dt_secs: f64) -> bool {
        if !self.position.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            let safe = if self.target.is_finite() {
                self.target
            } else {
                0.0
            };
            self.position = safe;
            self.target = safe;
            self.velocity = 0.0;
            return false;
        }
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return !self.is_settled();
        }
        if self.is_settled() {
            self.position = self.target;
            self.velocity = 0.0;
            return false;
        }

        let response = if self.config.response.is_finite() {
            self.config.response.clamp(0.01, 60.0)
        } else {
            0.25
        };
        let zeta = if self.config.damping_ratio.is_finite() {
            self.config.damping_ratio.clamp(0.05, 100.0)
        } else {
            1.0
        };
        let w0 = TAU / response;
        let y0 = self.position - self.target;
        let v0 = self.velocity;
        let t = dt_secs.min(10.0);

        let (y, v) = if (zeta - 1.0).abs() < 1e-5 {
            // Critically damped: y(t) = e^(-w0*t) * (y0 + (v0 + w0*y0)*t)
            let decay = (-w0 * t).exp();
            let c2 = v0 + w0 * y0;
            let yt = decay * (y0 + c2 * t);
            let vt = decay * (v0 - w0 * c2 * t);
            (yt, vt)
        } else if zeta < 1.0 {
            // Underdamped: damped sinusoid inside exponential envelope
            let wd = w0 * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * w0 * t).exp();
            let (sin_t, cos_t) = (wd * t).sin_cos();
            let a = y0;
            let b = (v0 + zeta * w0 * y0) / wd;
            let yt = decay * (a * cos_t + b * sin_t);
            let vt = decay * (v0 * cos_t - (zeta * w0 * v0 + w0 * w0 * y0) * sin_t / wd);
            (yt, vt)
        } else {
            // Overdamped: Vieta's cancellation-free root pair (`r1 * r2 = w0^2`) avoids
            // catastrophic cancellation (`-zeta*w0 + sqrt(zeta^2 - 1)*w0`) for large damping.
            let gamma = w0 * (zeta * zeta - 1.0).sqrt();
            let r2 = -(zeta * w0 + gamma);
            let r1 = (w0 * w0) / r2;
            let c1 = (v0 - r2 * y0) / (r1 - r2);
            let c2 = y0 - c1;
            let e1 = (r1 * t).exp();
            let e2 = (r2 * t).exp();
            let yt = c1 * e1 + c2 * e2;
            let vt = c1 * r1 * e1 + c2 * r2 * e2;
            (yt, vt)
        };

        if !y.is_finite() || !v.is_finite() {
            self.position = self.target;
            self.velocity = 0.0;
            return false;
        }

        self.position = self.target + y;
        self.velocity = v;

        if self.is_settled() {
            self.position = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critically_damped_spring_converges_monotonically_without_overshoot() {
        let mut s = Spring1D::settled(0.0, SpringConfig::CALM);
        s.set_target(100.0);
        let mut prev = 0.0;
        for _ in 0..120 {
            s.advance(1.0 / 60.0);
            assert!(s.value() >= prev - 1e-9, "monotonic rise violated");
            assert!(
                s.value() <= 100.0 + 1e-6,
                "critically damped spring overshot: {}",
                s.value()
            );
            prev = s.value();
        }
        assert!(s.is_settled());
        assert!((s.value() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn underdamped_spring_dissipates_energy_monotonically_and_settles() {
        let cfg = SpringConfig {
            response: 0.25,
            damping_ratio: 0.72,
            pos_eps: 0.05,
            vel_eps: 0.2,
        };
        let mut s = Spring1D::settled(0.0, cfg);
        s.set_target(100.0);
        let w0 = TAU / cfg.response;
        let energy = |sp: &Spring1D| {
            let y = sp.value() - sp.target();
            let v = sp.velocity();
            0.5 * v * v + 0.5 * w0 * w0 * y * y
        };
        let mut prev_e = energy(&s);
        let mut max_pos = 0.0f64;
        for _ in 0..180 {
            s.advance(1.0 / 60.0);
            let e = energy(&s);
            assert!(
                e <= prev_e + 1e-6,
                "Lyapunov mechanical energy must strictly dissipate ({prev_e} -> {e})"
            );
            prev_e = e;
            max_pos = max_pos.max(s.value());
        }
        assert!(
            max_pos > 100.0,
            "underdamped spring should subtly overshoot"
        );
        assert!(s.is_settled());
    }

    #[test]
    fn overdamped_spring_converges_and_mid_flight_interruption_preserves_continuity() {
        let cfg = SpringConfig {
            response: 0.25,
            damping_ratio: 1.4,
            pos_eps: 0.05,
            vel_eps: 0.2,
        };
        let mut s = Spring1D::settled(0.0, cfg);
        s.set_target(120.0);
        for _ in 0..6 {
            s.advance(1.0 / 60.0);
        }
        let pos_mid = s.value();
        let vel_mid = s.velocity();
        assert!(pos_mid > 0.0 && vel_mid > 0.0);

        // Interrupt target mid-flight back to 20.0: position & velocity must stay C^1 continuous
        s.set_target(20.0);
        assert_eq!(s.value(), pos_mid);
        assert_eq!(s.velocity(), vel_mid);
        for _ in 0..240 {
            s.advance(1.0 / 60.0);
        }
        assert!(s.is_settled());
        assert!((s.value() - 20.0).abs() < 1e-9);
    }

    #[test]
    fn large_dt_is_unconditionally_stable() {
        let mut s = Spring1D::settled(0.0, SpringConfig::SNAPPY);
        s.set_target(240.0);
        assert!(!s.advance(50.0));
        assert!(s.value().is_finite());
        assert_eq!(s.value(), 240.0);
        assert_eq!(s.velocity(), 0.0);
    }

    #[test]
    fn extreme_damping_and_non_finite_inputs_never_produce_nan_or_hang() {
        let extreme = SpringConfig {
            response: f64::INFINITY,
            damping_ratio: 1e12,
            pos_eps: 0.05,
            vel_eps: 0.2,
        };
        let mut s = Spring1D::settled(f64::NAN, extreme);
        assert!(s.value().is_finite());
        s.set_target(f64::INFINITY);
        s.set_target(100.0);
        // With response fallback 0.25s and zeta clamped to 100.0, slow root r1 ≈ -0.1257 s^-1
        // (tau ≈ 7.96 s), so 100 s decays displacement by exp(-12.57) ≈ 3.5e-6 (< 0.05).
        for _ in 0..100 {
            s.advance(1.0);
            assert!(s.value().is_finite());
            assert!(s.velocity().is_finite());
        }
        assert!(s.is_settled());
        assert!((s.value() - 100.0).abs() < 1e-6);

        // Non-finite thresholds must also converge cleanly rather than looping forever.
        let nan_eps = SpringConfig {
            response: 0.25,
            damping_ratio: 1.0,
            pos_eps: f64::NAN,
            vel_eps: f64::NEG_INFINITY,
        };
        let mut s2 = Spring1D::settled(0.0, nan_eps);
        s2.set_target(10.0);
        assert!(!s2.advance(5.0));
        assert!(s2.is_settled());
        assert_eq!(s2.value(), 10.0);
    }
}
