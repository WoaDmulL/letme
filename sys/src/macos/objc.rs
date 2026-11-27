use std::ffi::{CStr, c_char, c_void};
use std::io;
use std::slice;

use super::Object;

type Selector = *const c_void;

// objc/runtime.h, and the pool calls clang makes for `@autoreleasepool`
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Object;
    fn sel_registerName(name: *const c_char) -> Selector;
    safe fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

// objc/message.h
#[expect(
    clashing_extern_declarations,
    reason = "objc_msgSend takes the signature of the method it calls"
)]
#[link(name = "objc")]
unsafe extern "C" {
    #[link_name = "objc_msgSend"]
    fn send_object(receiver: Object, selector: Selector) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_unsigned(receiver: Object, selector: Selector) -> usize;
    #[link_name = "objc_msgSend"]
    fn send_integer(receiver: Object, selector: Selector) -> isize;
    #[link_name = "objc_msgSend"]
    fn send_pid(receiver: Object, selector: Selector) -> i32;
    #[link_name = "objc_msgSend"]
    fn send_double(receiver: Object, selector: Selector) -> f64;
    #[link_name = "objc_msgSend"]
    fn send_pointer(receiver: Object, selector: Selector) -> *const c_void;
    #[link_name = "objc_msgSend"]
    fn send_object_with_object(receiver: Object, selector: Selector, argument: Object) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_object_with_pid(receiver: Object, selector: Selector, pid: i32) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_object_with_bytes(
        receiver: Object,
        selector: Selector,
        bytes: *const c_void,
        length: usize,
    ) -> Object;
    #[link_name = "objc_msgSend"]
    fn send_bool_with_objects(
        receiver: Object,
        selector: Selector,
        first: Object,
        second: Object,
    ) -> i8;
    #[link_name = "objc_msgSend"]
    fn send_bool_with_unsigned(receiver: Object, selector: Selector, argument: usize) -> i8;
}

/// Runs `f` in an autorelease pool, which releases what `f` autoreleased once `f` returns. A
/// thread without a run loop has no pool of its own, so without one the objects would stay until
/// the thread ends.
pub(super) fn with_pool<T>(f: impl FnOnce() -> T) -> T {
    let pool = objc_autoreleasePoolPush();
    let result = f();
    // SAFETY: `pool` came from the push above, on this thread. Only `with_pool` pushes pools, so
    // any pushed after it belong to calls inside `f`, which popped them before returning.
    unsafe { objc_autoreleasePoolPop(pool) };
    result
}

pub(super) fn class(name: &CStr) -> io::Result<Object> {
    // SAFETY: `name` is a NUL-terminated string that lives until the call returns.
    let class = unsafe { objc_getClass(name.as_ptr()) };
    if class.is_null() {
        let name = name.to_string_lossy();
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("the Objective-C runtime has no class {name}"),
        ));
    }
    Ok(class)
}

/// Sends a message that takes no argument and returns an object, or nil.
///
/// # Safety
///
/// `receiver` is a live object or class whose method `name` has the signature `- (id)name`.
pub(super) unsafe fn object(receiver: Object, name: &CStr) -> Object {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_object(receiver, selector(name)) }
}

/// # Safety
///
/// `receiver` is a live object whose method `name` returns an `NSInteger`.
pub(super) unsafe fn integer(receiver: Object, name: &CStr) -> isize {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_integer(receiver, selector(name)) }
}

/// # Safety
///
/// `receiver` is a live object whose method `name` returns a `pid_t`.
pub(super) unsafe fn pid(receiver: Object, name: &CStr) -> i32 {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_pid(receiver, selector(name)) }
}

/// # Safety
///
/// `receiver` is a live object or class whose method `name` returns a `double`.
pub(super) unsafe fn double(receiver: Object, name: &CStr) -> f64 {
    // SAFETY: the caller promises the receiver and the method's signature. On x86-64 and arm64,
    // `objc_msgSend` returns a `double` the way a C function does.
    unsafe { send_double(receiver, selector(name)) }
}

/// # Safety
///
/// `receiver` is a live object or class whose method `name` takes one object and returns an
/// object.
pub(super) unsafe fn object_with_object(receiver: Object, name: &CStr, argument: Object) -> Object {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_object_with_object(receiver, selector(name), argument) }
}

/// # Safety
///
/// `receiver` is a live object or class whose method `name` takes a `pid_t` and returns an
/// object.
pub(super) unsafe fn object_with_pid(receiver: Object, name: &CStr, pid: i32) -> Object {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_object_with_pid(receiver, selector(name), pid) }
}

/// # Safety
///
/// `receiver` is a live object whose method `name` takes two objects and returns a `BOOL`.
pub(super) unsafe fn bool_with_objects(
    receiver: Object,
    name: &CStr,
    first: Object,
    second: Object,
) -> bool {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_bool_with_objects(receiver, selector(name), first, second) != 0 }
}

/// # Safety
///
/// `receiver` is a live object whose method `name` takes an `NSUInteger` and returns a `BOOL`.
pub(super) unsafe fn bool_with_unsigned(receiver: Object, name: &CStr, argument: usize) -> bool {
    // SAFETY: the caller promises the receiver and the method's signature.
    unsafe { send_bool_with_unsigned(receiver, selector(name), argument) != 0 }
}

/// An autoreleased `NSData` with a copy of `bytes`.
pub(super) fn data(bytes: &[u8]) -> io::Result<Object> {
    let class = class(c"NSData")?;
    // SAFETY: `+ (instancetype)dataWithBytes:(const void *)bytes length:(NSUInteger)length`
    // copies `bytes`, which live until the call returns.
    let data = unsafe {
        send_object_with_bytes(
            class,
            selector(c"dataWithBytes:length:"),
            bytes.as_ptr().cast(),
            bytes.len(),
        )
    };
    if data.is_null() {
        return Err(io::Error::other("cannot make an NSData"));
    }
    Ok(data)
}

/// A copy of the bytes of `data`.
///
/// # Safety
///
/// `data` is a live `NSData`.
pub(super) unsafe fn data_bytes(data: Object) -> Vec<u8> {
    // SAFETY: `- (NSUInteger)length`.
    let length = unsafe { send_unsigned(data, selector(c"length")) };
    if length == 0 {
        return Vec::new();
    }
    // SAFETY: `- (const void *)bytes` points at `length` bytes owned by `data`.
    let bytes = unsafe { send_pointer(data, selector(c"bytes")) };
    if bytes.is_null() {
        return Vec::new();
    }
    // SAFETY: `bytes` points at `length` bytes that live as long as `data`.
    unsafe { slice::from_raw_parts(bytes.cast::<u8>(), length) }.to_vec()
}

fn selector(name: &CStr) -> Selector {
    // SAFETY: `name` is a NUL-terminated string that lives until the call returns.
    unsafe { sel_registerName(name.as_ptr()) }
}
