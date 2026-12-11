//! 10-band peaking equalizer as a rodio [`Source`] adapter.

use std::time::Duration;

use oxitune_core::EQ_BANDS;
use rodio::{Source, source::SeekError};

/// Center frequencies of the bands, in Hz.
pub const EQ_FREQUENCIES: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];

/// Normalized biquad coefficients (a0 divided out).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

/// Direct-form-I filter memory for one channel.
#[derive(Debug, Clone, Copy, Default)]
pub struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl BiquadState {
    fn process(&mut self, filter: &Biquad, x: f32) -> f32 {
        let y = filter.b0 * x + filter.b1 * self.x1 + filter.b2 * self.x2
            - filter.a1 * self.y1
            - filter.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

impl Biquad {
    /// RBJ cookbook peaking EQ.
    pub fn peaking(frequency: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * frequency / sample_rate;
        let cos = w0.cos();
        let sin = w0.sin();
        let alpha = sin / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

/// Applies a bank of peaking filters to a source, per channel.
pub struct EqSource<S> {
    inner: S,
    filters: [Biquad; EQ_BANDS],
    states: Vec<[BiquadState; EQ_BANDS]>,
    channel: usize,
}

impl<S> EqSource<S>
where
    S: Source<Item = f32>,
{
    pub fn new(inner: S, gains_db: &[f32; EQ_BANDS]) -> Self {
        let sample_rate = inner.sample_rate() as f32;
        let channels = (inner.channels() as usize).max(1);
        let filters = std::array::from_fn(|band| {
            let frequency = EQ_FREQUENCIES[band].min(sample_rate * 0.45);
            Biquad::peaking(frequency, gains_db[band], 1.0, sample_rate)
        });
        Self {
            inner,
            filters,
            states: vec![[BiquadState::default(); EQ_BANDS]; channels],
            channel: 0,
        }
    }
}

impl<S> Iterator for EqSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.inner.next()?;
        let mut out = sample;
        for (filter, state) in self
            .filters
            .iter()
            .zip(self.states[self.channel].iter_mut())
        {
            out = state.process(filter, out);
        }
        self.channel = (self.channel + 1) % self.states.len();
        Some(out)
    }
}

impl<S> Source for EqSource<S>
where
    S: Source<Item = f32>,
{
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(position)?;
        // Filter memory belongs to the old position.
        for states in &mut self.states {
            *states = [BiquadState::default(); EQ_BANDS];
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rodio::buffer::SamplesBuffer;

    use super::*;

    const RATE: u32 = 44_100;

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn sine(frequency: f32, seconds: f32) -> Vec<f32> {
        let count = (RATE as f32 * seconds) as usize;
        (0..count)
            .map(|i| (2.0 * std::f32::consts::PI * frequency * i as f32 / RATE as f32).sin())
            .collect()
    }

    fn process(input: Vec<f32>, gains: [f32; EQ_BANDS]) -> Vec<f32> {
        let source = SamplesBuffer::new(1, RATE, input);
        EqSource::new(source, &gains).collect()
    }

    #[test]
    fn zero_gain_is_identity() {
        let input = sine(440.0, 0.1);
        let output = process(input.clone(), [0.0; EQ_BANDS]);
        for (a, b) in input.iter().zip(output.iter()) {
            assert!((a - b).abs() < 1e-3, "{a} != {b}");
        }
    }

    #[test]
    fn boosts_only_near_the_band() {
        let mut gains = [0.0; EQ_BANDS];
        gains[5] = 12.0; // 1 kHz

        let near = sine(1_000.0, 1.0);
        let near_out = process(near.clone(), gains);
        let near_ratio = rms(&near_out[4_000..]) / rms(&near[4_000..]);
        assert!(near_ratio > 2.0, "1 kHz boost too small: {near_ratio}");

        let far = sine(100.0, 1.0);
        let far_out = process(far.clone(), gains);
        let far_ratio = rms(&far_out[4_000..]) / rms(&far[4_000..]);
        assert!(far_ratio < 1.1, "100 Hz should be untouched: {far_ratio}");
    }

    #[test]
    fn keeps_channels_independent() {
        // Left: constant DC-ish tone, right: silence. Right must stay silent.
        let mut interleaved = Vec::new();
        for i in 0..4_410 {
            interleaved.push((i as f32 * 0.01).sin());
            interleaved.push(0.0);
        }
        let source = SamplesBuffer::new(2, RATE, interleaved);
        let mut gains = [0.0; EQ_BANDS];
        gains[5] = 9.0;
        let output: Vec<f32> = EqSource::new(source, &gains).collect();
        assert!(
            output
                .as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[1] == 0.0)
        );
    }
}
