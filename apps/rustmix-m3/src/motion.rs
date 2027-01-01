//! Google Material 3 Expressive spring-physics motion engine.
//!
//! Matches `MaterialTheme.motionScheme.expressive`:
//! - **Spatial** springs (position, size, shape): underdamped, subtle organic overshoot.
//! - **Effects** springs (color, opacity): critically damped, never overshoots.
//!
//! Animations step at ~60fps only while at least one spring is moving; once every
//! spring settles, the UI stops ticking so idle CPU remains **0%**.

use iced::Color;

/// Damped harmonic oscillator matching an M3 Expressive spring spec.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    /// Spatial spring (position / size / corner morph) — slight expressive overshoot.
    pub const fn spatial(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness: 380.0,
            damping: 26.0,
        }
    }

    /// Effects spring (color / opacity) — critically damped, zero overshoot.
    pub const fn effects(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness: 420.0,
            damping: 41.0,
        }
    }

    /// Set a new target without resetting current velocity (smooth retargeting).
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Snap immediately to `value` (used during active drag interactions).
    #[allow(dead_code)]
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// True when the spring is still moving noticeably toward its target.
    pub fn is_active(&self) -> bool {
        (self.target - self.value).abs() > 0.001 || self.velocity.abs() > 0.001
    }

    /// Semi-implicit Euler step clamped to `<= 32ms` for stability across hitches.
    pub fn step(&mut self, dt_secs: f32) -> bool {
        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let dt = dt_secs.clamp(0.001, 0.032);
        let force = (self.target - self.value) * self.stiffness;
        let drag = self.velocity * self.damping;
        self.velocity += (force - drag) * dt;
        self.value += self.velocity * dt;

        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
        }
        true
    }
}

/// Linear interpolation clamped to `0.0..=1.0`.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    let k = t.clamp(0.0, 1.0);
    a + (b - a) * k
}

/// Linear color interpolation clamped to `0.0..=1.0`.
pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let k = t.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * k,
        g: a.g + (b.g - a.g) * k,
        b: a.b + (b.b - a.b) * k,
        a: a.a + (b.a - a.a) * k,
    }
}
