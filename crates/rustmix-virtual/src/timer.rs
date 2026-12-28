//! High-resolution waitable timer for low-jitter audio pacing without busy-waiting.
//!
//! On Windows, `std::thread::sleep` defaults to ~15.6 ms system timer granularity,
//! which causes audio jitter/underruns and encourages CPU-burning spin loops.
//! `CreateWaitableTimerExW` with `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` gives
//! sub-millisecond wakeup accuracy for this thread only, without mutating the
//! global system timer resolution (unlike `timeBeginPeriod(1)`).

use std::time::{Duration, Instant};

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::ffi::c_void;
    use std::ptr;
    use std::time::{Duration, Instant};

    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
    const TIMER_MODIFY_STATE: u32 = 0x0002;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateWaitableTimerExW(
            security_attributes: *const c_void,
            timer_name: *const u16,
            flags: u32,
            desired_access: u32,
        ) -> *mut c_void;
        fn SetWaitableTimer(
            timer: *mut c_void,
            due_time: *const i64,
            period: i32,
            completion_routine: *const c_void,
            arg_to_completion_routine: *const c_void,
            resume: i32,
        ) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    pub struct HighResTimer {
        handle: *mut c_void,
    }

    // SAFETY: A waitable timer kernel handle has no thread affinity and may be
    // moved to another thread (each thread owns its own timer instance).
    unsafe impl Send for HighResTimer {}

    impl HighResTimer {
        pub fn new() -> Self {
            // Try Windows 10 1803+ / Windows 11 high-resolution timer first;
            // fall back to a regular waitable timer if unsupported.
            let access = TIMER_MODIFY_STATE | SYNCHRONIZE;
            let mut handle = unsafe {
                CreateWaitableTimerExW(
                    ptr::null(),
                    ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    access,
                )
            };
            if handle.is_null() {
                handle = unsafe { CreateWaitableTimerExW(ptr::null(), ptr::null(), 0, access) };
            }
            Self { handle }
        }

        pub fn sleep(&self, duration: Duration) {
            if duration.is_zero() {
                return;
            }
            if self.handle.is_null() {
                std::thread::sleep(duration);
                return;
            }
            let deadline = Instant::now() + duration;
            // Relative due time in negative 100-ns units.
            let hundred_ns = duration.as_nanos() / 100;
            let due_100ns = -i64::try_from(hundred_ns.max(1)).unwrap_or(i64::MAX);
            let ok = unsafe {
                SetWaitableTimer(
                    self.handle,
                    &raw const due_100ns,
                    0,
                    ptr::null(),
                    ptr::null(),
                    0,
                )
            };
            if ok == 0 {
                std::thread::sleep(duration);
                return;
            }
            if unsafe { WaitForSingleObject(self.handle, INFINITE) } != WAIT_OBJECT_0 {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    std::thread::sleep(remaining);
                }
            }
        }

        pub fn sleep_until(&self, deadline: Instant) {
            let now = Instant::now();
            if deadline > now {
                self.sleep(deadline.duration_since(now));
            }
        }
    }

    impl Default for HighResTimer {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Drop for HighResTimer {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                let _ = unsafe { CloseHandle(self.handle) };
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::{Duration, Instant};

    #[derive(Default)]
    pub struct HighResTimer;

    impl HighResTimer {
        pub const fn new() -> Self {
            Self
        }

        pub fn sleep(&self, duration: Duration) {
            if !duration.is_zero() {
                std::thread::sleep(duration);
            }
        }

        pub fn sleep_until(&self, deadline: Instant) {
            let now = Instant::now();
            if deadline > now {
                self.sleep(deadline.duration_since(now));
            }
        }
    }
}

/// Thread-owned high-resolution waitable timer with graceful fallback.
pub struct HighResTimer(imp::HighResTimer);

impl HighResTimer {
    /// Create a new timer instance (one per audio/pacing thread).
    pub fn new() -> Self {
        Self(imp::HighResTimer::new())
    }

    /// Block the current thread for `duration` without busy-spinning.
    pub fn sleep(&self, duration: Duration) {
        self.0.sleep(duration);
    }

    /// Block the current thread until `deadline` without busy-spinning.
    pub fn sleep_until(&self, deadline: Instant) {
        self.0.sleep_until(deadline);
    }
}

impl Default for HighResTimer {
    fn default() -> Self {
        Self::new()
    }
}
