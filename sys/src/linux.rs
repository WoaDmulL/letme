use std::ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::ptr;
use std::time::{Duration, Instant};

#[cfg(any(
    target_arch = "mips",
    target_arch = "mips64",
    target_arch = "mips32r6",
    target_arch = "mips64r6",
    target_arch = "sparc",
    target_arch = "sparc64"
))]
compile_error!("letme-sys has the generic Linux values of `SOL_SOCKET` and `O_CLOEXEC` only");

#[cfg(all(
    target_env = "musl",
    not(all(target_pointer_width = "64", target_endian = "little"))
))]
compile_error!("letme-sys knows the musl `msghdr` layout of 64-bit little-endian targets only");

/// Sends `bytes` with `fds` attached, and returns how many bytes went. The descriptors go with
/// the first byte, so the caller sends any rest without them.
pub fn send_with_fds(
    socket: &UnixStream,
    bytes: &[u8],
    fds: &[BorrowedFd<'_>],
) -> io::Result<usize> {
    if bytes.is_empty() && !fds.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "descriptors need at least one byte to go with",
        ));
    }
    let mut control = Control::new();
    let control_len = if fds.is_empty() {
        0
    } else {
        control.write_rights(fds)?
    };
    let mut iov = IoVec {
        base: bytes.as_ptr().cast_mut().cast(),
        len: bytes.len(),
    };
    let message = MsgHdr::new(&mut iov, &mut control, control_len);
    retry_interrupted(|| {
        // SAFETY: `message` points at `iov` and at `control`, which live until the call returns,
        // and `iov` at `bytes`. `control_len` is at most `CMSG_SPACE`, the size of `control`.
        // The kernel only reads through these pointers.
        let sent = unsafe { sendmsg(socket.as_raw_fd(), &raw const message, MSG_NOSIGNAL) };
        usize::try_from(sent).map_err(|_negative| io::Error::last_os_error())
    })
}

/// Reads into `buffer` and appends the descriptors that came with the bytes to `fds`, in order.
/// Returns how many bytes came; 0 when the peer closed the socket. A read timeout set on
/// `socket` applies.
pub fn recv_with_fds(
    socket: &UnixStream,
    buffer: &mut [u8],
    fds: &mut Vec<OwnedFd>,
) -> io::Result<usize> {
    let mut control = Control::new();
    let mut iov = IoVec {
        base: buffer.as_mut_ptr().cast(),
        len: buffer.len(),
    };
    let mut message = MsgHdr::new(&mut iov, &mut control, CMSG_SPACE);
    let received = retry_interrupted(|| {
        // SAFETY: `message` points at `iov` and at `control`, which live until the call returns,
        // and `iov` at `buffer`. The kernel writes at most `iov.len` bytes to `buffer` and
        // `CMSG_SPACE` bytes to `control`.
        let received = unsafe { recvmsg(socket.as_raw_fd(), &raw mut message, MSG_CMSG_CLOEXEC) };
        usize::try_from(received).map_err(|_negative| io::Error::last_os_error())
    })?;
    for raw in control.rights(message.control_len()) {
        // SAFETY: the kernel installed this descriptor in this process for this message, and
        // nothing else holds it.
        fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
    }
    if message.flags & MSG_CTRUNC != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the peer sent more than {MAX_FDS} descriptors at once"),
        ));
    }
    Ok(received)
}

/// A file that lives in memory only, for data another process maps, such as a keymap.
pub fn memfd(name: &CStr) -> io::Result<File> {
    // SAFETY: `name` is a NUL-terminated string that lives until the call returns.
    let fd = unsafe { memfd_create(name.as_ptr(), MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `memfd_create` returned a new descriptor that nothing else holds.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// A pipe, as its read end and its write end.
pub fn pipe() -> io::Result<(File, File)> {
    let mut fds: [c_int; 2] = [-1, -1];
    // SAFETY: `fds` has room for the two descriptors `pipe2` writes.
    if unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let [reader, writer] = fds;
    // SAFETY: `pipe2` returned two new descriptors that nothing else holds.
    let reader = unsafe { File::from_raw_fd(reader) };
    // SAFETY: as above, for the write end.
    let writer = unsafe { File::from_raw_fd(writer) };
    Ok((reader, writer))
}

/// Whether `fd` has data to read, or reached its end, before `timeout` passes.
pub fn wait_readable(fd: BorrowedFd<'_>, timeout: Duration) -> io::Result<bool> {
    wait_for(fd, POLLIN, timeout)
}

/// Whether `fd` takes [`PIPE_BUF`] bytes without blocking, or its reader closed it, before
/// `timeout` passes.
pub fn wait_writable(fd: BorrowedFd<'_>, timeout: Duration) -> io::Result<bool> {
    wait_for(fd, POLLOUT, timeout)
}

/// The most bytes a write to a pipe that [`wait_writable`] cleared takes without blocking.
pub const PIPE_BUF: usize = 4096;

/// Milliseconds of `CLOCK_MONOTONIC`, which input devices stamp their events with. The count
/// wraps, as event times do.
#[must_use]
pub fn monotonic_millis() -> u32 {
    let mut now = Timespec {
        seconds: 0,
        nanoseconds: 0,
    };
    // SAFETY: `now` is a `timespec` that lives until the call returns. `CLOCK_MONOTONIC` always
    // exists, so the call cannot fail.
    unsafe { clock_gettime(CLOCK_MONOTONIC, &raw mut now) };
    let millis = i128::from(now.seconds) * 1000 + i128::from(now.nanoseconds) / 1_000_000;
    u32::try_from(millis & i128::from(u32::MAX)).unwrap_or(0)
}

/// The most descriptors one call sends or receives, as libwayland allows per `sendmsg`.
const MAX_FDS: usize = 28;

/// `<sys/socket.h>`
const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;
const MSG_CTRUNC: c_int = 0x8;
const MSG_NOSIGNAL: c_int = 0x4000;
const MSG_CMSG_CLOEXEC: c_int = 0x4000_0000;
/// `<sys/mman.h>`
const MFD_CLOEXEC: c_uint = 1;
/// `<fcntl.h>`
const O_CLOEXEC: c_int = 0o2_000_000;
/// `<poll.h>`
const POLLIN: i16 = 1;
const POLLOUT: i16 = 4;
/// `<time.h>`
const CLOCK_MONOTONIC: c_int = 1;

unsafe extern "C" {
    fn sendmsg(socket: c_int, message: *const MsgHdr, flags: c_int) -> isize;
    fn recvmsg(socket: c_int, message: *mut MsgHdr, flags: c_int) -> isize;
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
    fn clock_gettime(clock: c_int, time: *mut Timespec) -> c_int;
}

/// Runs `call` again for as long as a signal interrupts it.
fn retry_interrupted<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

#[repr(C)]
struct IoVec {
    base: *mut c_void,
    len: usize,
}

#[cfg(not(target_env = "musl"))]
#[repr(C)]
struct MsgHdr {
    name: *mut c_void,
    name_len: u32,
    iov: *mut IoVec,
    iov_len: usize,
    control: *mut c_void,
    control_len: ControlLen,
    flags: c_int,
}

#[cfg(target_env = "musl")]
#[repr(C)]
struct MsgHdr {
    name: *mut c_void,
    name_len: u32,
    iov: *mut IoVec,
    iov_len: c_int,
    pad1: c_int,
    control: *mut c_void,
    control_len: ControlLen,
    pad2: c_int,
    flags: c_int,
}

/// The type of `msg_controllen` and of `cmsg_len`.
#[cfg(not(target_env = "musl"))]
type ControlLen = usize;
#[cfg(target_env = "musl")]
type ControlLen = u32;

#[cfg(not(target_env = "musl"))]
fn control_len_value(len: ControlLen) -> usize {
    len
}

#[cfg(target_env = "musl")]
fn control_len_value(len: ControlLen) -> usize {
    usize::try_from(len).unwrap_or(0)
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<IoVec>() == 16);
    assert!(size_of::<MsgHdr>() == 56);
    assert!(size_of::<PollFd>() == 8);
    assert!(size_of::<Timespec>() == 16);
};

impl MsgHdr {
    fn new(iov: &mut IoVec, control: &mut Control, control_len: usize) -> Self {
        let control_pointer = if control_len == 0 {
            ptr::null_mut()
        } else {
            control.0.as_mut_ptr().cast()
        };
        Self {
            name: ptr::null_mut(),
            name_len: 0,
            iov,
            iov_len: 1,
            control: control_pointer,
            control_len: ControlLen::try_from(control_len).unwrap_or(0),
            flags: 0,
            #[cfg(target_env = "musl")]
            pad1: 0,
            #[cfg(target_env = "musl")]
            pad2: 0,
        }
    }

    fn control_len(&self) -> usize {
        control_len_value(self.control_len)
    }
}

/// `cmsghdr`: its length, then level and type.
const CMSG_HEADER: usize = size_of::<usize>() + 2 * size_of::<c_int>();
const FD_SIZE: usize = size_of::<c_int>();
const CMSG_SPACE: usize = cmsg_align(CMSG_HEADER) + cmsg_align(MAX_FDS * FD_SIZE);

const fn cmsg_align(len: usize) -> usize {
    len.next_multiple_of(size_of::<usize>())
}

/// The ancillary data of one message.
#[repr(C, align(8))]
struct Control([u8; CMSG_SPACE]);

impl Control {
    fn new() -> Self {
        Self([0; CMSG_SPACE])
    }

    /// Writes one `SCM_RIGHTS` entry for `fds` and returns the length of the data.
    fn write_rights(&mut self, fds: &[BorrowedFd<'_>]) -> io::Result<usize> {
        if fds.len() > MAX_FDS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("cannot send more than {MAX_FDS} descriptors at once"),
            ));
        }
        let len = CMSG_HEADER + fds.len() * FD_SIZE;
        let mut entry = Vec::with_capacity(len);
        let cmsg_len = ControlLen::try_from(len).unwrap_or(0).to_ne_bytes();
        entry.extend_from_slice(&cmsg_len);
        entry.resize(size_of::<usize>(), 0);
        entry.extend_from_slice(&SOL_SOCKET.to_ne_bytes());
        entry.extend_from_slice(&SCM_RIGHTS.to_ne_bytes());
        entry.extend(fds.iter().flat_map(|fd| fd.as_raw_fd().to_ne_bytes()));
        for (slot, byte) in self.0.iter_mut().zip(entry) {
            *slot = byte;
        }
        Ok(cmsg_align(len))
    }

    /// The descriptors of every `SCM_RIGHTS` entry in the first `len` bytes.
    fn rights(&self, len: usize) -> Vec<c_int> {
        let mut fds = Vec::new();
        let mut rest = self.0.get(..len).unwrap_or(&self.0);
        while let Some((entry_len, level, kind)) = cmsg_header(rest) {
            let entry = rest.get(CMSG_HEADER..entry_len).unwrap_or(&[]);
            if level == SOL_SOCKET && kind == SCM_RIGHTS {
                let chunks = entry.chunks_exact(FD_SIZE);
                fds.extend(
                    chunks.filter_map(|chunk| chunk.try_into().ok().map(c_int::from_ne_bytes)),
                );
            }
            rest = rest.get(cmsg_align(entry_len)..).unwrap_or(&[]);
        }
        fds
    }
}

/// The length, level and type of the entry `bytes` starts with.
fn cmsg_header(bytes: &[u8]) -> Option<(usize, c_int, c_int)> {
    let (len, rest) = bytes.split_first_chunk::<{ size_of::<usize>() }>()?;
    let len = len.first_chunk::<{ size_of::<ControlLen>() }>()?;
    let len = control_len_value(ControlLen::from_ne_bytes(*len));
    let (level, rest) = rest.split_first_chunk::<4>()?;
    let (kind, _) = rest.split_first_chunk::<4>()?;
    (len >= CMSG_HEADER).then(|| {
        (
            len,
            c_int::from_ne_bytes(*level),
            c_int::from_ne_bytes(*kind),
        )
    })
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

fn wait_for(fd: BorrowedFd<'_>, events: i16, timeout: Duration) -> io::Result<bool> {
    let deadline = Instant::now().checked_add(timeout);
    let mut entry = PollFd {
        fd: fd.as_raw_fd(),
        events,
        revents: 0,
    };
    retry_interrupted(|| {
        let left = deadline.map_or(Duration::MAX, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        // SAFETY: `entry` is one valid entry that lives until the call returns.
        let ready = unsafe { poll(&raw mut entry, 1, whole_millis(left)) };
        if ready < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ready > 0)
    })
}

/// `poll`'s timeout: rounded up, so a wait shorter than a millisecond still waits.
fn whole_millis(wait: Duration) -> c_int {
    let millis = wait.as_nanos().div_ceil(1_000_000);
    c_int::try_from(millis).unwrap_or(c_int::MAX)
}

#[repr(C)]
struct Timespec {
    seconds: c_long,
    nanoseconds: c_long,
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, Write};
    use std::os::fd::AsFd;

    use super::*;

    fn read_back(fd: OwnedFd) -> String {
        let mut file = File::from(fd);
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    fn file_with(text: &str) -> File {
        let mut file = memfd(c"letme-test").unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file
    }

    #[test]
    fn descriptors_cross_a_socket_with_the_bytes() {
        let (left, right) = UnixStream::pair().unwrap();
        let file = file_with("shared");
        assert_eq!(send_with_fds(&left, b"hi", &[file.as_fd()]).unwrap(), 2);

        let mut buffer = [0; 8];
        let mut fds = Vec::new();
        assert_eq!(recv_with_fds(&right, &mut buffer, &mut fds).unwrap(), 2);
        assert_eq!(&buffer[..2], b"hi");
        assert_eq!(read_back(fds.pop().unwrap()), "shared");
    }

    #[test]
    fn bytes_without_descriptors_bring_none() {
        let (left, right) = UnixStream::pair().unwrap();
        send_with_fds(&left, b"plain", &[]).unwrap();
        let mut buffer = [0; 8];
        let mut fds = Vec::new();
        assert_eq!(recv_with_fds(&right, &mut buffer, &mut fds).unwrap(), 5);
        assert!(fds.is_empty());
    }

    #[test]
    fn several_descriptors_keep_their_order() {
        let (left, right) = UnixStream::pair().unwrap();
        let files = [file_with("first"), file_with("second")];
        let fds: Vec<BorrowedFd<'_>> = files.iter().map(AsFd::as_fd).collect();
        send_with_fds(&left, b"x", &fds).unwrap();
        let mut received = Vec::new();
        recv_with_fds(&right, &mut [0; 1], &mut received).unwrap();
        let texts: Vec<String> = received.into_iter().map(read_back).collect();
        assert_eq!(texts, ["first", "second"]);
    }

    #[test]
    fn descriptors_without_bytes_are_refused() {
        let (left, _right) = UnixStream::pair().unwrap();
        let file = file_with("lost");
        let error = send_with_fds(&left, b"", &[file.as_fd()]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_rights_entry_reads_back_as_its_descriptors() {
        let files = [file_with("a"), file_with("b")];
        let fds: Vec<BorrowedFd<'_>> = files.iter().map(AsFd::as_fd).collect();
        let mut control = Control::new();
        let len = control.write_rights(&fds).unwrap();
        let raw: Vec<c_int> = files.iter().map(AsRawFd::as_raw_fd).collect();
        assert_eq!(control.rights(len), raw);
    }

    #[test]
    fn an_entry_of_another_kind_is_skipped_and_a_short_header_ends_the_data() {
        let file = file_with("a");
        let mut control = Control::new();
        let len = control.write_rights(&[file.as_fd()]).unwrap();
        let kind_at = size_of::<usize>() + size_of::<c_int>();
        control.0[kind_at..kind_at + 4].copy_from_slice(&2_i32.to_ne_bytes());
        assert_eq!(control.rights(len), []);
        assert_eq!(control.rights(CMSG_HEADER - 1), []);
    }

    #[test]
    fn more_descriptors_than_one_call_carries_are_refused() {
        let file = file_with("a");
        let fds = vec![file.as_fd(); MAX_FDS + 1];
        let error = Control::new().write_rights(&fds).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_pipe_is_readable_once_written() {
        let (mut reader, mut writer) = pipe().unwrap();
        assert!(!wait_readable(reader.as_fd(), Duration::ZERO).unwrap());
        assert!(wait_writable(writer.as_fd(), Duration::ZERO).unwrap());
        writer.write_all(b"data").unwrap();
        drop(writer);
        assert!(wait_readable(reader.as_fd(), Duration::ZERO).unwrap());
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "data");
    }

    #[test]
    fn a_full_pipe_is_not_writable() {
        let (_reader, mut writer) = pipe().unwrap();
        let chunk = [0; PIPE_BUF];
        while wait_writable(writer.as_fd(), Duration::ZERO).unwrap() {
            writer.write_all(&chunk).unwrap();
        }
        assert!(!wait_writable(writer.as_fd(), Duration::from_millis(1)).unwrap());
    }

    #[test]
    fn a_wait_under_a_millisecond_still_waits() {
        assert_eq!(whole_millis(Duration::from_micros(10)), 1);
        assert_eq!(whole_millis(Duration::ZERO), 0);
        assert_eq!(whole_millis(Duration::MAX), c_int::MAX);
    }

    #[test]
    fn the_monotonic_clock_moves_forward() {
        let before = monotonic_millis();
        std::thread::sleep(Duration::from_millis(5));
        assert!(monotonic_millis().wrapping_sub(before) >= 5);
    }
}
