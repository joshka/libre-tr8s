//! The Mac's end of USB audio: plays into the hidden side of the device from `usb-device`, whose
//! other side other programs record from.
use std::ffi::{c_char, c_void};
use tr8s_emu::dsp::usb::TO_COMPUTER;

/// As in usb-device/driver.c.
const FEED: &std::ffi::CStr = c"tr8s-emulator-usb-feed";
/// The one that other programs see.
pub const NAME: &str = "TR-8S (emulator)";

type Render = Box<dyn FnMut(&mut [f32]) + Send>;

#[repr(C)]
struct Address(u32, u32, u32);

/// An `AudioBufferList` with one buffer.
#[repr(C)]
struct Buffers {
    count: u32,
    _padding: u32,
    channels: u32,
    bytes: u32,
    data: *mut f32,
}

const _: () = assert!(std::mem::offset_of!(Buffers, channels) == 8 && std::mem::offset_of!(Buffers, data) == 16);

type IoProc = unsafe extern "C" fn(u32, *const c_void, *const c_void, *const c_void, *mut Buffers, *const c_void, *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    fn AudioDeviceCreateIOProcID(device: u32, proc: IoProc, client: *mut c_void, id: *mut *mut c_void) -> i32;
    fn AudioDeviceDestroyIOProcID(device: u32, id: *mut c_void) -> i32;
    fn AudioDeviceStart(device: u32, id: *mut c_void) -> i32;
    fn AudioDeviceStop(device: u32, id: *mut c_void) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// Calls `render` for more sound until dropped: frames of 14 channels, which may be of any number.
pub struct UsbDevice {
    device: u32,
    id: *mut c_void,
    render: *mut Render,
}

// SAFETY: Core Audio takes these calls on any thread, and only its own uses `render` until `drop`.
unsafe impl Send for UsbDevice {}

unsafe extern "C" fn play(_: u32, _: *const c_void, _: *const c_void, _: *const c_void, out: *mut Buffers, _: *const c_void, client: *mut c_void) -> i32 {
    // SAFETY: `client` is the `Render` that `open` made, which outlives the calls. The device has one
    // stream of floats, so `out` has one buffer; anything else is left alone.
    unsafe {
        let out = &mut *out;
        if out.count == 1 && out.channels as usize == TO_COMPUTER && !out.data.is_null() {
            let sound = std::slice::from_raw_parts_mut(out.data, out.bytes as usize / 4);
            (*client.cast::<Render>())(sound);
        }
    }
    0
}

/// The feed's number, if the device is installed.
fn find() -> Option<u32> {
    const SYSTEM: u32 = 1;
    const UTF8: u32 = 0x0800_0100;
    let by_uid = Address(u32::from_be_bytes(*b"uidd"), u32::from_be_bytes(*b"glob"), 0);
    let (mut device, mut size) = (0u32, 4u32);
    // SAFETY: the qualifier is a CFString and the answer a u32, as this property has them.
    let err = unsafe {
        let uid = CFStringCreateWithCString(std::ptr::null(), FEED.as_ptr(), UTF8);
        let err = AudioObjectGetPropertyData(SYSTEM, &by_uid, 8, (&raw const uid).cast(), &mut size, (&raw mut device).cast());
        CFRelease(uid);
        err
    };
    (err == 0 && device != 0).then_some(device)
}

/// Whether the device is there to play into.
pub fn installed() -> bool {
    // Tests have the pretended one.
    cfg!(test) || find().is_some()
}

impl UsbDevice {
    pub fn open(render: Render) -> Result<UsbDevice, String> {
        let device = find().ok_or("its audio device isn't installed. Run “make install” in the emulator's usb-device folder")?;
        let mut opened = UsbDevice { device, id: std::ptr::null_mut(), render: Box::into_raw(Box::new(render)) };
        // SAFETY: `play` matches the type and `render` lives until `drop` has stopped the calls.
        let err = unsafe {
            match AudioDeviceCreateIOProcID(device, play, opened.render.cast(), &mut opened.id) {
                0 => AudioDeviceStart(device, opened.id),
                err => err,
            }
        };
        if err == 0 { Ok(opened) } else { Err(format!("Core Audio error {err}")) }
    }
}

impl Drop for UsbDevice {
    fn drop(&mut self) {
        // SAFETY: called from outside `play`, these return once it is done for good.
        unsafe {
            if !self.id.is_null() {
                AudioDeviceStop(self.device, self.id);
                AudioDeviceDestroyIOProcID(self.device, self.id);
            }
            drop(Box::from_raw(self.render));
        }
    }
}

/// A device for tests, which need none installed: takes 5 ms at a time, as the clock says.
#[cfg(test)]
pub struct Pretend(std::sync::Arc<std::sync::atomic::AtomicBool>, Option<std::thread::JoinHandle<()>>);

#[cfg(test)]
impl Pretend {
    pub fn open(mut render: Render) -> Pretend {
        use std::sync::atomic::Ordering::Relaxed;
        let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let running = on.clone();
        let thread = std::thread::spawn(move || {
            let (start, mut done) = (std::time::Instant::now(), 0u128);
            let mut sound = vec![0.0; 480 * TO_COMPUTER];
            while running.load(Relaxed) {
                while start.elapsed().as_millis() / 5 > done {
                    render(&mut sound);
                    done += 1;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        Pretend(on, Some(thread))
    }
}

#[cfg(test)]
impl Drop for Pretend {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self.1.take().unwrap().join();
    }
}
