use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct MixPlanInput {
    pub a_start: f64,
    pub b_entry: f64,
    pub duration: f64,
    pub handover: f64,
    pub announce: f64,
    pub clock_a: Vec<[f64; 2]>,
    pub clock_b: Vec<[f64; 2]>,
    pub incoming_gain: f64,
    pub lead_beat: bool,
    pub lead_body: bool,
    #[serde(default)]
    pub band_knots: Vec<[f64; 7]>,
    #[serde(default)]
    pub filter_knots: Vec<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub struct MixClock {
    pub points: Vec<[f64; 2]>,
    pub stretch_end: f64,
    pub outgoing: bool,
    pub handover: f64,
    #[allow(dead_code)]
    pub incoming_gain: f64,
    pub announce: f64,
    pub lead_beat: bool,
    pub lead_body: bool,
    pub band_knots: Vec<[f64; 7]>,
    pub filter_knots: Vec<[f64; 3]>,
}

impl MixClock {
    pub fn parse(points: Vec<[f64; 2]>) -> Result<Self, String> {
        if points.len() < 2 || points.len() > 10_000 {
            return Err("Invalid mix clock".to_string());
        }
        let mut stretch_end = 0.0;
        let mut parsed = Vec::with_capacity(points.len());
        for next in points {
            if !next[0].is_finite() || !next[1].is_finite() || next[0] < 0.0 || next[1] < 0.0 {
                return Err("Invalid clock position".to_string());
            }
            if let Some(prev) = parsed.last() {
                let prev: &[f64; 2] = prev;
                if next[0] <= prev[0] || next[1] <= prev[1] {
                    return Err("Invalid mix clock speed".to_string());
                }
                let rate = (next[1] - prev[1]) / (next[0] - prev[0]);
                if !(0.84..=1.19).contains(&rate) {
                    return Err("Invalid mix clock speed".to_string());
                }
                if (rate - 1.0).abs() > 1e-7 {
                    stretch_end = next[1];
                }
            }
            parsed.push(next);
        }
        Ok(Self {
            points: parsed,
            stretch_end,
            outgoing: false,
            handover: 0.0,
            incoming_gain: 1.0,
            announce: 0.0,
            lead_beat: false,
            lead_body: false,
            band_knots: Vec::new(),
            filter_knots: Vec::new(),
        })
    }

    pub fn set_bands(&mut self, values: Vec<[f64; 7]>, duration: f64) -> Result<(), String> {
        if values.len() > 32 {
            return Err("Invalid band envelope".to_string());
        }
        let mut knots: Vec<[f64; 7]> = Vec::with_capacity(values.len());
        for row in values {
            for (i, &val) in row.iter().enumerate() {
                if !val.is_finite() || val < 0.0 || (i > 0 && val > 1.0) {
                    return Err("Invalid band gain".to_string());
                }
            }
            if let Some(last) = knots.last()
                && row[0] <= last[0]
            {
                return Err("Unordered band envelope".to_string());
            }
            knots.push(row);
        }
        if !knots.is_empty() {
            if knots.len() < 2
                || knots.first().unwrap()[0] != 0.0
                || (knots.last().unwrap()[0] - duration).abs() > 1e-6
            {
                return Err("Band envelope outside transition".to_string());
            }
            let first = knots.first().unwrap();
            let last = knots.last().unwrap();
            for i in 1..7 {
                let expected_first = if i <= 3 { 1.0 } else { 0.0 };
                let expected_last = if i <= 3 { 0.0 } else { 1.0 };
                if first[i] != expected_first || last[i] != expected_last {
                    return Err("Discontinuous band envelope endpoints".to_string());
                }
            }
        }
        self.band_knots = knots;
        Ok(())
    }

    pub fn set_filters(&mut self, values: Vec<[f64; 3]>, duration: f64) -> Result<(), String> {
        if values.len() > 32 {
            return Err("Invalid filter sweep".to_string());
        }
        let mut knots: Vec<[f64; 3]> = Vec::with_capacity(values.len());
        for row in values {
            if !row[0].is_finite()
                || row[0] < 0.0
                || knots.last().is_some_and(|last| row[0] <= last[0])
            {
                return Err("Unordered filter sweep".to_string());
            }
            for &cutoff in &row[1..3] {
                if !cutoff.is_finite() || !(10.0..=24000.0).contains(&cutoff) {
                    return Err("Invalid filter cutoff".to_string());
                }
            }
            knots.push(row);
        }
        if !knots.is_empty()
            && (knots.len() < 2
                || knots.first().unwrap()[0] != 0.0
                || (knots.last().unwrap()[0] - duration).abs() > 1e-6)
        {
            return Err("Filter sweep outside transition".to_string());
        }
        self.filter_knots = knots;
        Ok(())
    }

    pub fn cutoffs(&self, time: f64) -> [f64; 2] {
        let idx = self.filter_knots.partition_point(|p| p[0] < time);
        let b = if idx >= self.filter_knots.len() {
            self.filter_knots.last().unwrap()
        } else {
            &self.filter_knots[idx]
        };
        let a = if idx == 0 {
            b
        } else {
            &self.filter_knots[idx - 1]
        };
        let p = if a[0] == b[0] {
            0.0
        } else {
            ((time - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0)
        };
        [a[1] * (b[1] / a[1]).powf(p), a[2] * (b[2] / a[2]).powf(p)]
    }

    pub fn bands(&self, time: f64) -> [f64; 6] {
        let idx = self.band_knots.partition_point(|p| p[0] < time);
        let b = if idx >= self.band_knots.len() {
            self.band_knots.last().unwrap()
        } else {
            &self.band_knots[idx]
        };
        let a = if idx == 0 {
            b
        } else {
            &self.band_knots[idx - 1]
        };
        let p = if a[0] == b[0] {
            0.0
        } else {
            ((time - a[0]) / (b[0] - a[0])).clamp(0.0, 1.0)
        };
        let s = p * p * (3.0 - 2.0 * p);
        let mut gains = [0.0_f64; 6];
        for i in 0..6 {
            gains[i] = a[i + 1] + (b[i + 1] - a[i + 1]) * s;
        }
        gains
    }

    fn map(&self, value: f64, input: usize, output: usize) -> f64 {
        let first = self.points.first().unwrap();
        if value <= first[input] {
            return first[output] + value - first[input];
        }
        let last = self.points.last().unwrap();
        if value >= last[input] {
            return last[output] + value - last[input];
        }
        let idx = self.points.partition_point(|p| p[input] < value);
        let previous = &self.points[idx - 1];
        let next = &self.points[idx];
        previous[output]
            + (value - previous[input]) * (next[output] - previous[output])
                / (next[input] - previous[input])
    }

    pub fn source(&self, output: f64) -> f64 {
        self.map(output, 0, 1)
    }

    pub fn output(&self, source: f64) -> f64 {
        self.map(source, 1, 0)
    }

    pub fn rate(&self, source_position: f64) -> f64 {
        let first = self.points.first().unwrap()[1];
        let last = self.points.last().unwrap()[1];
        if source_position < first || source_position >= last {
            return 1.0;
        }
        let time = self.output(source_position);
        (self.source(time + 0.01) - self.source(time)) / 0.01
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_clock_validates_speed_bounds_and_maps_round_trip() {
        assert!(MixClock::parse(vec![[0.0, 0.0], [1.0, 1.5]]).is_err());
        assert!(MixClock::parse(vec![[0.0, 0.0], [1.0, 0.5]]).is_err());

        let clock = MixClock::parse(vec![[0.0, 10.0], [2.0, 12.2], [4.0, 14.4]]).unwrap();
        assert!((clock.stretch_end - 14.4).abs() < 1e-9);
        assert!((clock.source(1.0) - 11.1).abs() < 1e-9);
        assert!((clock.output(11.1) - 1.0).abs() < 1e-9);
        assert!((clock.rate(11.1) - 1.1).abs() < 1e-6);
        assert!((clock.rate(15.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn mix_clock_band_and_filter_knots_interpolate() {
        let mut clock = MixClock::parse(vec![[0.0, 0.0], [4.0, 4.0]]).unwrap();
        clock
            .set_bands(
                vec![
                    [0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0],
                    [4.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                ],
                4.0,
            )
            .unwrap();
        let mid = clock.bands(2.0);
        assert!((mid[0] - 0.5).abs() < 1e-9);
        assert!((mid[3] - 0.5).abs() < 1e-9);

        clock
            .set_filters(vec![[0.0, 16000.0, 3000.0], [4.0, 250.0, 15.0]], 4.0)
            .unwrap();
        let cut = clock.cutoffs(2.0);
        assert!((cut[0] - (16000.0_f64 * 250.0).sqrt()).abs() < 1e-6);
    }
}
