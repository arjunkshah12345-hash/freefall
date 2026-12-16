//! Downmix and linear resample to 16 kHz mono.

use std::sync::Mutex;

/// Preallocated sample queue. The mic callback appends without dropping, and
/// the buffer grows only when transcription is slower than capture.
pub struct SampleQueue {
    inner: Mutex<Vec<f32>>,
}

impl SampleQueue {
    pub fn new(prealloc: usize) -> Self {
        Self {
            inner: Mutex::new(Vec::with_capacity(prealloc)),
        }
    }

    pub fn push_mapped<T: Copy>(&self, data: &[T], channels: usize, mut map: impl FnMut(T) -> f32) {
        let ch = channels.max(1);
        let mut buf = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        if ch == 1 {
            buf.reserve(data.len());
            for sample in data {
                buf.push(map(*sample));
            }
            return;
        }
        buf.reserve(data.len() / ch);
        for frame in data.chunks_exact(ch) {
            let mut sum = 0.0f32;
            for sample in frame {
                sum += map(*sample);
            }
            buf.push(sum / ch as f32);
        }
    }

    pub fn drain_into(&self, out: &mut Vec<f32>) {
        let mut buf = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        if buf.is_empty() {
            out.clear();
            return;
        }
        out.clear();
        std::mem::swap(out, &mut buf);
        if buf.capacity() < out.capacity() {
            buf.reserve(out.capacity());
        }
    }
}

pub fn to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / channels;
    let mut out = Vec::with_capacity(frames);
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        out.push(sum / channels as f32);
    }
    out
}

pub fn resample_linear(input: &[f32], from_hz: u32, to_hz: u32) -> Vec<f32> {
    if input.is_empty() || from_hz == 0 || to_hz == 0 {
        return Vec::new();
    }
    if from_hz == to_hz {
        return input.to_vec();
    }
    let out_len = ((input.len() as u64 * to_hz as u64) / from_hz as u64).max(1) as usize;
    let step = from_hz as f64 / to_hz as f64;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * step;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = input.get(idx).copied().unwrap_or(0.0);
        let b = input.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn queue_drains_without_repeating_samples() {
        let queue = SampleQueue::new(4);
        queue.push_mapped(&[1.0f32, 2.0], 1, |sample| sample);
        let mut out = Vec::new();
        queue.drain_into(&mut out);
        assert_eq!(out, vec![1.0, 2.0]);
        queue.push_mapped(&[3.0f32], 1, |sample| sample);
        queue.drain_into(&mut out);
        assert_eq!(out, vec![3.0]);
        queue.drain_into(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn queue_keeps_samples_past_the_prealloc() {
        let queue = SampleQueue::new(4);
        queue.push_mapped(&[1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0], 1, |sample| sample);
        let mut out = Vec::new();
        queue.drain_into(&mut out);
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn queue_keeps_samples_while_the_consumer_is_busy() {
        let queue = Arc::new(SampleQueue::new(8));
        let producer = {
            let queue = queue.clone();
            thread::spawn(move || {
                for i in 0..1_000 {
                    queue.push_mapped(&[i as f32], 1, |sample| sample);
                }
            })
        };
        thread::sleep(Duration::from_millis(5));
        producer.join().unwrap();
        let mut out = Vec::new();
        queue.drain_into(&mut out);
        assert_eq!(out.len(), 1_000);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[999], 999.0);
    }

    #[test]
    fn stereo_average() {
        let mono = to_mono(&[0.0, 1.0, 0.5, 0.5], 2);
        assert_eq!(mono, vec![0.5, 0.5]);
    }

    #[test]
    fn upsample_holds_endpoints() {
        let up = resample_linear(&[0.0, 1.0], 8_000, 16_000);
        assert!(up.len() >= 2);
        assert!((up[0] - 0.0).abs() < 1e-4);
        assert!(up.iter().all(|s| *s >= -0.01 && *s <= 1.01));
    }
}
