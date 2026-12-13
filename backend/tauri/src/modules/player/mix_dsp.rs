use std::collections::VecDeque;
use std::f64::consts::PI;

/// Band gains ordered as `[A low, mid, high, B low, mid, high]`.
pub fn mix_gains(
    time: f64,
    duration: f64,
    swap: f64,
    lead_beat: bool,
    lead_body: bool,
) -> [f64; 6] {
    let smooth = |value: f64| {
        let p = value.clamp(0.0, 1.0);
        p * p * (3.0 - 2.0 * p)
    };
    let entry = smooth(time / (duration * 0.15).min(1.0));
    let half = (duration * 0.05).min(0.25);
    let exchange = smooth((time - swap + half) / (2.0 * half));
    let settle = smooth((time - swap) / (duration * 0.15).min(2.0));
    let cut = (duration * 0.1).min(1.0);
    let body = 1.0 - smooth((time - duration + cut) / cut);
    let low = if lead_beat { 0.3 } else { 0.0 };
    let mid = if lead_body { 0.22 } else { 0.1 };
    let high = if lead_beat {
        0.6 + 0.4 * smooth(time / (0.4 * swap))
    } else {
        0.6
    };

    [
        1.0 - exchange,
        body,
        (1.0 - 0.9 * settle) * body,
        low * entry + (1.0 - low) * settle,
        mid * entry + (1.0 - mid) * exchange,
        high * entry + (1.0 - high) * exchange,
    ]
}

#[derive(Clone, Default)]
struct SvfStage {
    s1: [f64; 2],
    s2: [f64; 2],
}

/// A 24 dB/oct low- or high-pass whose cutoff may move every sample: two state-variable
/// stages (Simper's trapezoidal form), which stay stable and click-free under modulation.
#[derive(Clone)]
pub struct SweepFilter {
    stages: [SvfStage; 2],
    a1: f64,
    a2: f64,
    a3: f64,
    high: bool,
}

impl SweepFilter {
    const K: f64 = std::f64::consts::SQRT_2;

    pub fn new(high: bool) -> Self {
        Self {
            stages: [SvfStage::default(), SvfStage::default()],
            a1: 1.0,
            a2: 0.0,
            a3: 0.0,
            high,
        }
    }

    pub fn reset(&mut self) {
        self.stages = [SvfStage::default(), SvfStage::default()];
    }

    pub fn set_cutoff(&mut self, frequency: f64, rate: f64) {
        let g = (PI * frequency.clamp(10.0, rate * 0.45) / rate).tan();
        self.a1 = 1.0 / (1.0 + g * (g + Self::K));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    pub fn process(&mut self, value: f32, channel: usize) -> f32 {
        let mut x = value as f64;
        for stage in &mut self.stages {
            let s1 = &mut stage.s1[channel];
            let s2 = &mut stage.s2[channel];
            let v3 = x - *s2;
            let v1 = self.a1 * *s1 + self.a2 * v3;
            let v2 = *s2 + self.a2 * *s1 + self.a3 * v3;
            *s1 = 2.0 * v1 - *s1;
            *s2 = 2.0 * v2 - *s2;
            x = if self.high { x - Self::K * v1 - v2 } else { v2 };
        }
        x as f32
    }
}

#[derive(Clone, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    fn configure(&mut self, frequency: f64, rate: f64, high: bool) {
        let omega = 2.0 * PI * frequency / rate;
        let cosine = omega.cos();
        let alpha = omega.sin() / std::f64::consts::SQRT_2;
        self.b0 = (if high { 1.0 + cosine } else { 1.0 - cosine }) / 2.0 / (1.0 + alpha);
        self.b1 = if high { -2.0 * self.b0 } else { 2.0 * self.b0 };
        self.b2 = self.b0;
        self.a1 = -2.0 * cosine / (1.0 + alpha);
        self.a2 = (1.0 - alpha) / (1.0 + alpha);
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }

    fn process(&mut self, value: f64, channel: usize) -> f64 {
        let output = self.b0 * value + self.z1[channel];
        self.z1[channel] = self.b1 * value - self.a1 * output + self.z2[channel];
        self.z2[channel] = self.b2 * value - self.a2 * output;
        output
    }
}

#[derive(Clone, Default)]
struct Slope {
    first: Biquad,
    second: Biquad,
}

impl Slope {
    fn configure(&mut self, frequency: f64, rate: f64, high: bool) {
        self.first.configure(frequency, rate, high);
        self.second.configure(frequency, rate, high);
    }

    fn process(&mut self, value: f64, channel: usize) -> f64 {
        let first = self.first.process(value, channel);
        self.second.process(first, channel)
    }
}

/// Linkwitz-Riley crossovers at 180 Hz and 2 kHz; unity gains preserve magnitude.
#[derive(Clone, Default)]
pub struct MixBands {
    low: Slope,
    rest: Slope,
    low_below: Slope,
    low_above: Slope,
    mid: Slope,
    high: Slope,
}

impl MixBands {
    pub fn configure(&mut self, rate: u32) {
        let r = rate as f64;
        self.low.configure(180.0, r, false);
        self.rest.configure(180.0, r, true);
        self.low_below.configure(2000.0, r, false);
        self.low_above.configure(2000.0, r, true);
        self.mid.configure(2000.0, r, false);
        self.high.configure(2000.0, r, true);
    }

    pub fn process(
        &mut self,
        value: f32,
        channel: usize,
        low_gain: f64,
        mid_gain: f64,
        high_gain: f64,
    ) -> f32 {
        let v = value as f64;
        let low = self.low.process(v, channel);
        let rest = self.rest.process(v, channel);
        let low_aligned =
            self.low_below.process(low, channel) + self.low_above.process(low, channel);
        (low_aligned * low_gain
            + self.mid.process(rest, channel) * mid_gain
            + self.high.process(rest, channel) * high_gain) as f32
    }
}

#[derive(Clone, Copy, Default)]
struct PeakEntry {
    position: u64,
    required: f32,
}

/// Five milliseconds of lookahead, with a shared stereo gain envelope.
pub struct OutputLimiter {
    latency: usize,
    frames: VecDeque<[f32; 2]>,
    minima: VecDeque<PeakEntry>,
    release_step: f64,
    position: u64,
    gain: f64,
    attack_step: f64,
}

impl OutputLimiter {
    pub fn new(sample_rate: u32) -> Self {
        let mut limiter = Self {
            latency: 0,
            frames: VecDeque::new(),
            minima: VecDeque::new(),
            release_step: 0.0,
            position: 0,
            gain: 1.0,
            attack_step: 0.0,
        };
        limiter.set_sample_rate(sample_rate);
        limiter
    }

    pub fn set_sample_rate(&mut self, rate: u32) {
        self.latency = ((rate as usize) * 5 / 1000).max(1);
        self.frames = VecDeque::with_capacity(self.latency + 1);
        self.minima = VecDeque::with_capacity(self.latency + 1);
        self.release_step = 1.0 / ((rate as f64) * 0.05);
        self.reset();
    }

    pub fn reset(&mut self) {
        self.frames.clear();
        self.minima.clear();
        self.position = 0;
        self.gain = 1.0;
        self.attack_step = 0.0;
    }

    pub fn process(&mut self, left: f32, right: f32, ceiling: f32) -> [f32; 2] {
        self.frames.push_back([left, right]);
        let peak = left.abs().max(right.abs()).max(ceiling);
        let required = ceiling / peak;
        let oldest = self.position.saturating_sub(self.latency as u64);
        while let Some(front) = self.minima.front()
            && front.position < oldest
        {
            self.minima.pop_front();
        }
        while let Some(back) = self.minima.back()
            && back.required >= required
        {
            self.minima.pop_back();
        }
        self.minima.push_back(PeakEntry {
            position: self.position,
            required,
        });
        self.position += 1;

        let target = self
            .minima
            .front()
            .map(|p| p.required as f64)
            .unwrap_or(1.0);
        if target < self.gain {
            self.attack_step = self
                .attack_step
                .max((self.gain - target) / (self.latency as f64));
            self.gain = target.max(self.gain - self.attack_step);
        } else {
            self.attack_step = 0.0;
            self.gain = target.min(self.gain + self.release_step);
        }

        if self.frames.len() <= self.latency {
            return [0.0, 0.0];
        }

        let [out_l, out_r] = self.frames.pop_front().unwrap();
        let g = self.gain as f32;
        [out_l * g, out_r * g]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_bands_unity_gains_preserve_signal_energy() {
        let mut bands = MixBands::default();
        bands.configure(48_000);
        let mut input_energy = 0.0_f64;
        let mut output_energy = 0.0_f64;
        for i in 0..4800 {
            let s = ((2.0 * PI * 440.0 * (i as f64)) / 48_000.0).sin() as f32 * 0.5;
            let y = bands.process(s, 0, 1.0, 1.0, 1.0);
            if i > 1000 {
                input_energy += (s as f64) * (s as f64);
                output_energy += (y as f64) * (y as f64);
            }
        }
        let ratio = output_energy / input_energy;
        assert!((ratio - 1.0).abs() < 0.02, "energy ratio = {ratio}");
    }

    #[test]
    fn sweep_filter_stays_finite_under_rapid_modulation() {
        let mut lp = SweepFilter::new(false);
        let mut hp = SweepFilter::new(true);
        for i in 0..4000 {
            let f = 100.0 + ((i % 200) as f64) * 80.0;
            lp.set_cutoff(f, 48_000.0);
            hp.set_cutoff(f, 48_000.0);
            let s = ((i as f64) * 0.05).sin() as f32;
            assert!(lp.process(s, 0).is_finite());
            assert!(hp.process(s, 0).is_finite());
        }
    }

    #[test]
    fn output_limiter_enforces_peak_ceiling() {
        let mut limiter = OutputLimiter::new(48_000);
        let ceiling = 0.841395_f32;
        let mut max_out = 0.0_f32;
        for i in 0..1000 {
            let x = if (300..350).contains(&i) { 1.8 } else { 0.2 };
            let [l, r] = limiter.process(x, -x, ceiling);
            max_out = max_out.max(l.abs()).max(r.abs());
        }
        assert!(max_out <= ceiling + 1e-4, "max_out = {max_out}");
    }
}
