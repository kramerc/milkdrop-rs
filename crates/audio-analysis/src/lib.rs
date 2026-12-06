//! MilkDrop 2 sound analysis.
//!
//! Ports `FFT` (fft.cpp) and `CPlugin::DoCustomSoundAnalysis`. Each frame takes 576 samples
//! per channel in Winamp units (roughly ±128). The left channel goes through a 1024-point FFT
//! with a Hann envelope and the log equaliser. The bottom half of the 512-bin spectrum is
//! summed into three linear bands; bass, mid and treb are those sums relative to a long-term
//! average.

pub const NUM_SAMPLES: usize = 576;
pub const FFT_BINS: usize = 512;

/// Radix-2 FFT, as in fft.cpp: bit reversal plus per-stage twiddle recurrence, all in f32.
pub struct Fft {
    samples_in: usize,
    nfreq: usize,
    bitrev: Vec<usize>,
    cossin: Vec<[f32; 2]>,
    envelope: Option<Vec<f32>>,
    equalize: Option<Vec<f32>>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Fft {
    /// `FFT::Init(samples_in, samples_out, bEqualize, envelope_power)`.
    pub fn new(samples_in: usize, samples_out: usize, equalize: bool, envelope_power: f32) -> Self {
        let nfreq = samples_out * 2;
        let mut bitrev: Vec<usize> = (0..nfreq).collect();
        let mut j = 0usize;
        for i in 0..nfreq {
            if j > i {
                bitrev.swap(i, j);
            }
            let mut m = nfreq >> 1;
            while m >= 1 && j >= m {
                j -= m;
                m >>= 1;
            }
            j += m;
        }
        let mut cossin = Vec::new();
        let mut dftsize = 2;
        while dftsize <= nfreq {
            let theta = -2.0f32 * std::f32::consts::PI / dftsize as f32;
            cossin.push([theta.cos(), theta.sin()]);
            dftsize <<= 1;
        }
        let envelope = (envelope_power > 0.0).then(|| {
            let mult = 1.0 / samples_in as f32 * std::f32::consts::TAU;
            (0..samples_in)
                .map(|i| {
                    let e = 0.5 + 0.5 * (i as f32 * mult - std::f32::consts::FRAC_PI_2).sin();
                    if envelope_power == 1.0 {
                        e
                    } else {
                        e.powf(envelope_power)
                    }
                })
                .collect()
        });
        let equalize = equalize.then(|| {
            let half = nfreq / 2;
            let inv = 1.0 / half as f32;
            (0..half)
                .map(|i| -0.02 * ((half - i) as f32 * inv).ln())
                .collect()
        });
        Self {
            samples_in,
            nfreq,
            bitrev,
            cossin,
            envelope,
            equalize,
            re: vec![0.0; nfreq],
            im: vec![0.0; nfreq],
        }
    }

    /// `time_to_frequency_domain`: magnitude spectrum of `input` into `out[..nfreq/2]`.
    pub fn forward(&mut self, input: &[f32], out: &mut [f32]) {
        let n = self.nfreq;
        for i in 0..n {
            let idx = self.bitrev[i];
            self.re[i] = if idx < self.samples_in {
                match &self.envelope {
                    Some(e) => input[idx] * e[idx],
                    None => input[idx],
                }
            } else {
                0.0
            };
        }
        self.im.fill(0.0);
        let (re, im) = (&mut self.re, &mut self.im);
        let mut dftsize = 2;
        let mut t = 0;
        while dftsize <= n {
            let [wpr, wpi] = self.cossin[t];
            let (mut wr, mut wi) = (1.0f32, 0.0f32);
            let h = dftsize >> 1;
            for m in 0..h {
                let mut i = m;
                while i < n {
                    let j = i + h;
                    let tr = wr * re[j] - wi * im[j];
                    let ti = wr * im[j] + wi * re[j];
                    re[j] = re[i] - tr;
                    im[j] = im[i] - ti;
                    re[i] += tr;
                    im[i] += ti;
                    i += dftsize;
                }
                let wtemp = wr;
                wr = wtemp * wpr - wi * wpi;
                wi = wi * wpr + wtemp * wpi;
            }
            dftsize <<= 1;
            t += 1;
        }
        for i in 0..n / 2 {
            let mag = (re[i] * re[i] + im[i] * im[i]).sqrt();
            out[i] = match &self.equalize {
                Some(eq) => eq[i] * mag,
                None => mag,
            };
        }
    }
}

/// `AdjustRateToFPS`: the per-frame decay rate at `actual_fps` equivalent to `rate` at `fps1`.
pub fn adjust_rate_to_fps(rate: f32, fps1: f32, actual_fps: f32) -> f32 {
    rate.powf(fps1).powf(1.0 / actual_fps)
}

/// One frame of analysed sound (`td_mysounddata`).
#[derive(Clone)]
pub struct SoundFrame {
    /// Waveform per channel, Winamp units.
    pub wave: [[f32; NUM_SAMPLES]; 2],
    /// Left-channel spectrum.
    pub spectrum: [f32; FFT_BINS],
    pub imm: [f32; 3],
    pub avg: [f32; 3],
    pub long_avg: [f32; 3],
    /// `bass`, `mid`, `treb`.
    pub imm_rel: [f32; 3],
    /// `bass_att`, `mid_att`, `treb_att`.
    pub avg_rel: [f32; 3],
}

impl Default for SoundFrame {
    fn default() -> Self {
        Self {
            wave: [[0.0; NUM_SAMPLES]; 2],
            spectrum: [0.0; FFT_BINS],
            imm: [0.0; 3],
            avg: [0.0; 3],
            long_avg: [0.0; 3],
            imm_rel: [1.0; 3],
            avg_rel: [1.0; 3],
        }
    }
}

pub struct Analyzer {
    fft: Fft,
    frame: u64,
    pub sound: SoundFrame,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        // myfft.Init(576, MY_FFT_SAMPLES, -1): equalisation on, envelope power 1.
        Self {
            fft: Fft::new(NUM_SAMPLES, FFT_BINS, true, 1.0),
            frame: 0,
            sound: SoundFrame::default(),
        }
    }

    /// Analyse one frame. `left`/`right` are in Winamp units (see [`to_winamp_units`]).
    pub fn analyze(
        &mut self,
        left: &[f32; NUM_SAMPLES],
        right: &[f32; NUM_SAMPLES],
        fps: f32,
    ) -> &SoundFrame {
        let fps = if fps.is_finite() && fps > 0.0 {
            fps
        } else {
            30.0
        };
        let s = &mut self.sound;
        s.wave[0] = *left;
        s.wave[1] = *right;
        s.spectrum.fill(0.0);
        self.fft.forward(left, &mut s.spectrum);

        for i in 0..3 {
            let start = FFT_BINS * i / 6;
            let end = FFT_BINS * (i + 1) / 6;
            s.imm[i] = s.spectrum[start..end].iter().sum();
        }
        for i in 0..3 {
            let rate = if s.imm[i] > s.avg[i] { 0.2 } else { 0.5 };
            let rate = adjust_rate_to_fps(rate, 30.0, fps);
            s.avg[i] = s.avg[i] * rate + s.imm[i] * (1.0 - rate);

            let rate = if self.frame < 50 { 0.9 } else { 0.992 };
            let rate = adjust_rate_to_fps(rate, 30.0, fps);
            s.long_avg[i] = s.long_avg[i] * rate + s.imm[i] * (1.0 - rate);

            if s.long_avg[i].abs() < 0.001 {
                s.imm_rel[i] = 1.0;
                s.avg_rel[i] = 1.0;
            } else {
                s.imm_rel[i] = s.imm[i] / s.long_avg[i];
                s.avg_rel[i] = s.avg[i] / s.long_avg[i];
            }
        }
        self.frame += 1;
        &self.sound
    }
}

/// Convert `[-1, 1]` samples to Winamp's units. Winamp delivered 8-bit samples converted with
/// `(b ^ 128) - 128`, so the values span `[-128, 127]`.
pub fn to_winamp_units(samples: &[f32], out: &mut [f32; NUM_SAMPLES]) {
    for (o, s) in out
        .iter_mut()
        .zip(samples.iter().chain(std::iter::repeat(&0.0)))
    {
        *o = (s * 128.0).clamp(-128.0, 127.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_finds_tone() {
        let mut fft = Fft::new(NUM_SAMPLES, FFT_BINS, false, 1.0);
        // Bin 64 of a 1024-point FFT.
        let input: Vec<f32> = (0..NUM_SAMPLES)
            .map(|i| (i as f32 * 64.0 * std::f32::consts::TAU / 1024.0).sin())
            .collect();
        let mut out = [0.0; FFT_BINS];
        fft.forward(&input, &mut out);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!((63..=65).contains(&peak), "peak {peak}");
    }

    #[test]
    fn silence_gives_unity_levels() {
        let mut a = Analyzer::new();
        let z = [0.0; NUM_SAMPLES];
        let s = a.analyze(&z, &z, 60.0);
        assert_eq!(s.imm_rel, [1.0; 3]);
    }

    #[test]
    fn bass_hit_raises_bass() {
        let mut a = Analyzer::new();
        let quiet: [f32; NUM_SAMPLES] =
            std::array::from_fn(|i| 10.0 * (i as f32 * 0.05).sin() + 10.0 * (i as f32 * 1.3).sin());
        for _ in 0..200 {
            a.analyze(&quiet, &quiet, 60.0);
        }
        let loud: [f32; NUM_SAMPLES] = std::array::from_fn(|i| 100.0 * (i as f32 * 0.05).sin());
        let s = a.analyze(&loud, &loud, 60.0);
        assert!(s.imm_rel[0] > 2.0, "bass {}", s.imm_rel[0]);
    }
}
