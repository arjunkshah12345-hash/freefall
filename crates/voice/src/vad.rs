//! Energy voice-activity detector with an adaptive noise floor.
//! Speech ends after 600 ms of silence.

const FRAME_MS: u32 = 20;
const END_MS: u32 = 600;
const ABS_FLOOR: f32 = 0.008;

#[derive(Debug, Clone)]
pub struct Vad {
    floor: f32,
    voiced: bool,
    silence_ms: u32,
    speech_ms: u32,
    sum_rms: f64,
    frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub started: bool,
    pub speaking: bool,
    pub ended: bool,
    pub rms: f32,
    pub mean_rms: f32,
    pub floor: f32,
}

impl Default for Vad {
    fn default() -> Self {
        Self {
            floor: 0.002,
            voiced: false,
            silence_ms: 0,
            speech_ms: 0,
            sum_rms: 0.0,
            frames: 0,
        }
    }
}

impl Vad {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self {
            floor: self.floor,
            ..Self::default()
        };
    }

    /// Feed one 20 ms frame of mono audio. Other lengths are still scored as one frame.
    pub fn push(&mut self, frame: &[f32]) -> Step {
        let rms = rms(frame);
        let thresh = (self.floor * 3.0).max(ABS_FLOOR);
        let hot = rms > thresh;
        let mut started = false;
        let mut ended = false;
        if !hot {
            let target = rms.min(self.floor * 1.05 + 0.0005);
            self.floor = (self.floor * 0.9 + target * 0.1).clamp(0.0002, 0.05);
        }
        if hot {
            if !self.voiced {
                started = true;
                self.speech_ms = 0;
                self.sum_rms = 0.0;
                self.frames = 0;
            }
            self.voiced = true;
            self.silence_ms = 0;
            self.speech_ms += FRAME_MS;
            self.sum_rms += rms as f64;
            self.frames += 1;
        } else if self.voiced {
            self.silence_ms += FRAME_MS;
            if self.silence_ms >= END_MS {
                ended = true;
                self.voiced = false;
                self.silence_ms = 0;
            }
        }
        let mean_rms = if self.frames == 0 {
            0.0
        } else {
            (self.sum_rms / self.frames as f64) as f32
        };
        Step {
            started,
            speaking: self.voiced,
            ended,
            rms,
            mean_rms,
            floor: self.floor,
        }
    }
}

pub fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame.iter().map(|s| (*s as f64) * (*s as f64)).sum();
    (sum / frame.len() as f64).sqrt() as f32
}

pub fn near_silence(mean_rms: f32, floor: f32) -> bool {
    mean_rms < (floor * 4.0).max(0.012)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32) -> Vec<f32> {
        vec![level; 320]
    }

    #[test]
    fn silence_does_not_start() {
        let mut vad = Vad::new();
        let step = vad.push(&tone(0.0));
        assert!(!step.started);
        assert!(!step.speaking);
    }

    #[test]
    fn loud_then_600ms_silence_ends() {
        let mut vad = Vad::new();
        let start = vad.push(&tone(0.2));
        assert!(start.started && start.speaking);
        let mut ended = false;
        for _ in 0..(600 / 20) {
            ended = vad.push(&tone(0.0)).ended;
        }
        assert!(ended);
        assert!(!vad.voiced);
    }

    #[test]
    fn floor_drops_on_quiet_audio() {
        let mut vad = Vad::new();
        vad.floor = 0.02;
        for _ in 0..40 {
            vad.push(&tone(0.0));
        }
        assert!(vad.floor < 0.01);
    }

    #[test]
    fn near_silence_uses_the_floor() {
        assert!(near_silence(0.001, 0.002));
        assert!(!near_silence(0.2, 0.002));
    }
}
