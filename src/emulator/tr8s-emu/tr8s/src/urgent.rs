//! Priority for threads that make sound.

/// Asks macOS for this thread to run on time, as audio needs: up to 3 ms of work in every 5.
/// On a busy Mac this is what makes live sound possible.
pub fn urgent() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_self() -> *mut std::ffi::c_void;
            fn pthread_mach_thread_np(thread: *mut std::ffi::c_void) -> u32;
            fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
            fn thread_policy_set(thread: u32, flavor: u32, info: *const u32, count: u32) -> i32;
        }
        const TIME_CONSTRAINT: u32 = 2;
        let mut base = [1u32; 2];
        // SAFETY: changes only this thread's own scheduling, with a structure of the four words that
        // this policy takes. If it's refused, the thread stays an ordinary one.
        unsafe {
            mach_timebase_info(&mut base);
            let ms = |n: u64| (n * 1_000_000 * base[1] as u64 / base[0] as u64) as u32;
            thread_policy_set(pthread_mach_thread_np(pthread_self()), TIME_CONSTRAINT, [ms(5), ms(3), ms(5), 1].as_ptr(), 4);
        }
    }
}
