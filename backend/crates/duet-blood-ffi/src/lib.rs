//! Safe Rust FFI bindings to the `duet_blood` Blood static library.

use std::ffi::CStr;

mod sys {
    extern "C" {
        pub fn duet_blood_rl_new(tokens_per_sec: u64, burst: u64, max_keys: u64) -> u64;
        pub fn duet_blood_rl_check(
            handle: u64,
            key_ptr: *const u8,
            key_len: usize,
            now_ns: u64,
            weight: u64,
            retry_after_ns_out: *mut u64,
        ) -> i32;
        pub fn duet_blood_rl_prune(handle: u64, now_ns: u64) -> u64;
        pub fn duet_blood_rl_drop(handle: u64) -> bool;

        pub fn duet_blood_audio_metrics(
            samples_ptr: *const i16,
            samples_len: usize,
            rms_x1000_out: *mut u64,
            peak_out: *mut u64,
            speech_score_x1000_out: *mut u64,
        ) -> i32;

        pub fn duet_blood_format_meeting_id(
            raw_ptr: *const u8,
            raw_len: usize,
            out_ptr: *mut u8,
            out_len: usize,
        ) -> u64;

        pub fn blood_last_trap_code() -> i32;
        pub fn blood_last_trap_msg() -> *const libc::c_char;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateDecision {
    Allowed,
    Denied { retry_after_ns: u64 },
    InvalidOrExceedsBurst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioMetrics {
    pub rms_x1000: u64,
    pub peak: u64,
    pub speech_score_x1000: u64,
    pub clipping: bool,
}

/// Thread-safe sharded GCRA rate limiter backed by Blood's `ratelimit::ShardedKeyedLimiter`.
pub struct BloodRateLimiter {
    handle: u64,
}

unsafe impl Send for BloodRateLimiter {}
unsafe impl Sync for BloodRateLimiter {}

impl BloodRateLimiter {
    pub fn new(tokens_per_sec: u64, burst: u64, max_keys: u64) -> Option<Self> {
        let handle = unsafe { sys::duet_blood_rl_new(tokens_per_sec, burst, max_keys) };
        if handle == 0 {
            None
        } else {
            Some(Self { handle })
        }
    }

    pub fn check(&self, key: &str, now_ns: u64, weight: u64) -> RateDecision {
        let mut retry_after_ns: u64 = 0;
        let rc = unsafe {
            sys::duet_blood_rl_check(
                self.handle,
                key.as_ptr(),
                key.len(),
                now_ns,
                weight,
                &mut retry_after_ns,
            )
        };
        match rc {
            1 => RateDecision::Allowed,
            0 => RateDecision::Denied { retry_after_ns },
            _ => RateDecision::InvalidOrExceedsBurst,
        }
    }

    pub fn prune(&self, now_ns: u64) -> u64 {
        unsafe { sys::duet_blood_rl_prune(self.handle, now_ns) }
    }
}

impl Drop for BloodRateLimiter {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = sys::duet_blood_rl_drop(self.handle);
            }
            self.handle = 0;
        }
    }
}

pub fn analyze_pcm16(samples: &[i16]) -> Option<AudioMetrics> {
    if samples.is_empty() {
        return None;
    }
    let mut rms_x1000 = 0u64;
    let mut peak = 0u64;
    let mut speech_score_x1000 = 0u64;
    let rc = unsafe {
        sys::duet_blood_audio_metrics(
            samples.as_ptr(),
            samples.len(),
            &mut rms_x1000,
            &mut peak,
            &mut speech_score_x1000,
        )
    };
    if rc < 0 {
        None
    } else {
        Some(AudioMetrics {
            rms_x1000,
            peak,
            speech_score_x1000,
            clipping: rc == 1,
        })
    }
}

pub fn format_meeting_id(raw: &str) -> Option<String> {
    let mut buf = [0u8; 16];
    let n = unsafe {
        sys::duet_blood_format_meeting_id(raw.as_ptr(), raw.len(), buf.as_mut_ptr(), buf.len())
    };
    if n == 0 || (n as usize) > buf.len() {
        None
    } else {
        std::str::from_utf8(&buf[..(n as usize)])
            .ok()
            .map(ToOwned::to_owned)
    }
}

pub fn last_trap_message() -> Option<String> {
    let code = unsafe { sys::blood_last_trap_code() };
    if code == 0 {
        return None;
    }
    let ptr = unsafe { sys::blood_last_trap_msg() };
    if ptr.is_null() {
        Some(format!("blood trap code {code}"))
    } else {
        let msg = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        Some(format!("blood trap ({code}): {msg}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_ffi_works_across_threads() {
        let lim = std::sync::Arc::new(BloodRateLimiter::new(20, 5, 1024).unwrap());
        assert_eq!(lim.check("user-1", 1_000_000_000, 3), RateDecision::Allowed);
        assert_eq!(lim.check("user-1", 1_000_000_000, 2), RateDecision::Allowed);
        match lim.check("user-1", 1_000_000_000, 1) {
            RateDecision::Denied { retry_after_ns } => assert!(retry_after_ns > 0),
            other => panic!("expected denied, got {other:?}"),
        }

        let mut handles = Vec::new();
        for tid in 0..4 {
            let l = lim.clone();
            handles.push(std::thread::spawn(move || {
                let key = format!("thread-{tid}");
                assert_eq!(l.check(&key, 2_000_000_000, 1), RateDecision::Allowed);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert!(last_trap_message().is_none());
    }

    #[test]
    fn audio_metrics_and_meeting_id_ffi() {
        let samples: Vec<i16> = (0..320)
            .map(|i| if (i % 20) < 10 { 5000 } else { -5000 })
            .collect();
        let m = analyze_pcm16(&samples).unwrap();
        assert!(m.rms_x1000 > 100);
        assert_eq!(m.peak, 5000);
        assert!(m.speech_score_x1000 > 500);
        assert!(!m.clipping);

        assert_eq!(format_meeting_id("482 910 3741").as_deref(), Some("482-910-3741"));
        assert_eq!(format_meeting_id("invalid"), None);
    }
}
