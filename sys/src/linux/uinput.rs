//! Virtual input devices through `/dev/uinput`, as `<linux/uinput.h>` defines them.

use std::ffi::{c_int, c_long, c_ulong};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::Path;

/// A virtual keyboard or mouse. The kernel removes it when this is dropped, and with it the
/// events no app has read yet.
#[derive(Debug)]
pub struct UinputDevice {
    file: File,
}

impl UinputDevice {
    /// Creates a device named `name` through `path`, normally `/dev/uinput`, that has the
    /// `EV_KEY` codes `keys` and the `EV_REL` axes `axes`.
    pub fn create(path: &Path, name: &str, keys: &[u16], axes: &[u16]) -> io::Result<Self> {
        let setup = Setup::new(name)?;
        let device = Self {
            file: OpenOptions::new().write(true).open(path)?,
        };
        device.enable(EV_KEY, UI_SET_KEYBIT, keys)?;
        device.enable(EV_REL, UI_SET_RELBIT, axes)?;
        // SAFETY: `UI_DEV_SETUP` reads one `uinput_setup`, which `setup` is and outlives the call.
        check(unsafe { ioctl(device.file.as_raw_fd(), UI_DEV_SETUP, &raw const setup) })?;
        // SAFETY: `UI_DEV_CREATE` takes no argument.
        check(unsafe { ioctl(device.file.as_raw_fd(), UI_DEV_CREATE) })?;
        Ok(device)
    }

    /// Sends `events`, each a type, a code and a value, then a `SYN_REPORT`, so an app reads
    /// them as one.
    pub fn send(&mut self, events: &[(u16, u16, i32)]) -> io::Result<()> {
        let mut bytes = Vec::new();
        for &(kind, code, value) in events.iter().chain([(EV_SYN, SYN_REPORT, 0)].iter()) {
            bytes.extend_from_slice(&event(kind, code, value));
        }
        self.file.write_all(&bytes)
    }

    fn enable(&self, kind: u16, request: c_ulong, codes: &[u16]) -> io::Result<()> {
        if codes.is_empty() {
            return Ok(());
        }
        self.set(UI_SET_EVBIT, kind)?;
        codes.iter().try_for_each(|&code| self.set(request, code))
    }

    fn set(&self, request: c_ulong, value: u16) -> io::Result<()> {
        // SAFETY: the `UI_SET_*BIT` requests take an integer, not a pointer.
        check(unsafe { ioctl(self.file.as_raw_fd(), request, c_ulong::from(value)) })
    }
}

// <linux/input-event-codes.h>
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const SYN_REPORT: u16 = 0;
// <linux/input.h>
const BUS_VIRTUAL: u16 = 6;
/// `UINPUT_MAX_NAME_SIZE`, with the NUL.
const NAME_SIZE: usize = 80;

/// Power, MIPS and SPARC give the direction of `_IOC` three bits, not two. Their size field
/// shrinks to 13 bits, which still holds every size here.
const THREE_DIRECTION_BITS: bool = cfg!(any(
    target_arch = "powerpc",
    target_arch = "powerpc64",
    target_arch = "mips",
    target_arch = "mips64",
    target_arch = "mips32r6",
    target_arch = "mips64r6",
    target_arch = "sparc",
    target_arch = "sparc64"
));
/// The direction bits of `_IOC`: none and write.
const IOC_NONE: c_ulong = if THREE_DIRECTION_BITS { 0x2000_0000 } else { 0 };
const IOC_WRITE: c_ulong = if THREE_DIRECTION_BITS {
    0x8000_0000
} else {
    0x4000_0000
};

/// `UINPUT_IOCTL_BASE`, `'U'`, in the type bits.
const UINPUT: c_ulong = 0x55 << 8;
const UI_DEV_CREATE: c_ulong = IOC_NONE | UINPUT | 1;
/// The size bits hold the 92 bytes of `uinput_setup`.
const UI_DEV_SETUP: c_ulong = IOC_WRITE | (92 << 16) | UINPUT | 3;
/// The size bits hold the 4 bytes of an `int`.
const UI_SET_EVBIT: c_ulong = IOC_WRITE | (4 << 16) | UINPUT | 0x64;
const UI_SET_KEYBIT: c_ulong = IOC_WRITE | (4 << 16) | UINPUT | 0x65;
const UI_SET_RELBIT: c_ulong = IOC_WRITE | (4 << 16) | UINPUT | 0x66;

/// The `time` of `input_event`: two `__kernel_ulong_t`, which x32 makes 64-bit. The kernel
/// stamps the events itself, so it stays zero.
const TIME_SIZE: usize = if cfg!(all(target_arch = "x86_64", target_pointer_width = "32")) {
    16
} else {
    2 * size_of::<c_long>()
};

unsafe extern "C" {
    /// glibc declares `request` an `unsigned long` and musl an `int`; both read it from the same
    /// register, and every request here fits in 32 bits.
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

/// `struct uinput_setup`
#[repr(C)]
struct Setup {
    bus_type: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; NAME_SIZE],
    ff_effects_max: u32,
}

const _: () = assert!(size_of::<Setup>() == 92);

impl Setup {
    fn new(name: &str) -> io::Result<Self> {
        let mut bytes = [0; NAME_SIZE];
        let fits = name.len() < NAME_SIZE && !name.contains('\0');
        let Some(start) = bytes.get_mut(..name.len()).filter(|_| fits) else {
            let message = "a uinput device name has at most 79 bytes and no NUL";
            return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
        };
        start.copy_from_slice(name.as_bytes());
        Ok(Self {
            bus_type: BUS_VIRTUAL,
            vendor: 0,
            product: 0,
            version: 1,
            name: bytes,
            ff_effects_max: 0,
        })
    }
}

/// `struct input_event` in the byte order of this machine.
fn event(kind: u16, code: u16, value: i32) -> Vec<u8> {
    let mut bytes = vec![0; TIME_SIZE];
    bytes.extend_from_slice(&kind.to_ne_bytes());
    bytes.extend_from_slice(&code.to_ne_bytes());
    bytes.extend_from_slice(&value.to_ne_bytes());
    bytes
}

fn check(result: c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_is_the_kernels_input_event() {
        let bytes = event(EV_KEY, 30, 1);
        assert_eq!(bytes.len(), TIME_SIZE + 8);
        assert!(bytes[..TIME_SIZE].iter().all(|&byte| byte == 0));
        let mut fields = 1u16.to_ne_bytes().to_vec();
        fields.extend_from_slice(&30u16.to_ne_bytes());
        fields.extend_from_slice(&1i32.to_ne_bytes());
        assert_eq!(bytes[TIME_SIZE..], fields);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn an_event_takes_24_bytes_on_64_bit_linux() {
        assert_eq!(event(EV_SYN, SYN_REPORT, 0).len(), 24);
    }

    #[test]
    fn the_requests_have_the_kernels_numbers() {
        let expected = if THREE_DIRECTION_BITS {
            [0x2000_5501, 0x805c_5503, 0x8004_5564]
        } else {
            [0x5501, 0x405c_5503, 0x4004_5564]
        };
        assert_eq!([UI_DEV_CREATE, UI_DEV_SETUP, UI_SET_EVBIT], expected);
    }

    #[test]
    fn a_name_too_long_for_the_kernel_is_refused() {
        assert!(Setup::new(&"a".repeat(79)).is_ok());
        assert!(Setup::new(&"a".repeat(80)).is_err());
        assert!(Setup::new("a\0b").is_err());
        assert_eq!(Setup::new("letme").unwrap().name[..6], *b"letme\0");
    }

    #[test]
    fn a_missing_device_file_is_an_error() {
        let path = Path::new("/nonexistent/uinput");
        let error = UinputDevice::create(path, "letme", &[30], &[])
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
