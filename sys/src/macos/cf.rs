use std::ffi::c_void;
use std::io;
use std::ptr::{self, NonNull};

use super::Object;

/// `kCFStringEncodingUTF8`.
const UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt32Type`.
const SINT32: isize = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct Range {
    location: isize,
    length: isize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Range>() == 16 && align_of::<Range>() == 8);

/// `CFDictionaryKeyCallBacks` and `CFDictionaryValueCallBacks`. Only their address is used.
#[repr(C)]
struct CallBacks {
    _opaque: [u8; 0],
}

// CFBase.h, CFString.h, CFArray.h, CFDictionary.h, CFNumber.h, CFData.h
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(object: Object) -> Object;
    fn CFRelease(object: Object);
    fn CFEqual(first: Object, second: Object) -> u8;
    fn CFGetTypeID(object: Object) -> usize;
    safe fn CFStringGetTypeID() -> usize;
    safe fn CFArrayGetTypeID() -> usize;
    safe fn CFDictionaryGetTypeID() -> usize;
    safe fn CFNumberGetTypeID() -> usize;
    pub(super) safe fn CFDataGetTypeID() -> usize;
    fn CFDataGetBytePtr(data: Object) -> *const u8;
    fn CFStringCreateWithBytes(
        allocator: Object,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
    ) -> Object;
    fn CFStringGetLength(string: Object) -> isize;
    fn CFStringGetBytes(
        string: Object,
        range: Range,
        encoding: u32,
        loss_byte: u8,
        external: u8,
        buffer: *mut u8,
        capacity: isize,
        used: *mut isize,
    ) -> isize;
    fn CFArrayGetCount(array: Object) -> isize;
    fn CFArrayGetValueAtIndex(array: Object, index: isize) -> Object;
    fn CFDictionaryCreate(
        allocator: Object,
        keys: *const Object,
        values: *const Object,
        count: isize,
        key_callbacks: *const CallBacks,
        value_callbacks: *const CallBacks,
    ) -> Object;
    fn CFDictionaryGetValue(dictionary: Object, key: Object) -> Object;
    fn CFNumberGetValue(number: Object, kind: isize, value: *mut c_void) -> u8;
    pub(super) safe static kCFBooleanTrue: Object;
    pub(super) safe static kCFBooleanFalse: Object;
    safe static kCFTypeDictionaryKeyCallBacks: CallBacks;
    safe static kCFTypeDictionaryValueCallBacks: CallBacks;
}

/// A Core Foundation object this code holds one reference to.
#[derive(Debug)]
pub(super) struct Owned(NonNull<c_void>);

impl Owned {
    /// `None` when `object` is null, which is how a Create or Copy function fails.
    ///
    /// # Safety
    ///
    /// `object` is null, or a Core Foundation object whose reference the caller hands over.
    pub(super) unsafe fn new(object: Object) -> Option<Self> {
        NonNull::new(object.cast_mut()).map(Self)
    }

    /// A reference of its own to `object`, which someone else owns. `None` when it is null.
    ///
    /// # Safety
    ///
    /// `object` is null, or a live Core Foundation object.
    pub(super) unsafe fn retain(object: Object) -> Option<Self> {
        let object = NonNull::new(object.cast_mut())?;
        // SAFETY: the caller promises a live object; `Owned` releases the reference this adds.
        unsafe { CFRetain(object.as_ptr()) };
        Some(Self(object))
    }

    pub(super) fn as_object(&self) -> Object {
        self.0.as_ptr().cast_const()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `Owned::new` was handed one reference, or `Owned::retain` took one, and this
        // releases it once.
        unsafe { CFRelease(self.as_object()) };
    }
}

pub(super) fn string(text: &str) -> io::Result<Owned> {
    let length = isize::try_from(text.len()).map_err(io::Error::other)?;
    // SAFETY: `text` is `length` bytes of UTF-8 that live until the call returns; Core Foundation
    // copies them.
    let string = unsafe { CFStringCreateWithBytes(ptr::null(), text.as_ptr(), length, UTF8, 0) };
    // SAFETY: a Create function hands over the reference it returns.
    unsafe { Owned::new(string) }.ok_or_else(|| io::Error::other("cannot make a CFString"))
}

/// The text of `object`, or `None` when it is not a string.
///
/// # Safety
///
/// `object` is a Core Foundation object that lives until the call returns.
pub(super) unsafe fn string_value(object: Object) -> Option<String> {
    // SAFETY: the caller promises a live object.
    if unsafe { CFGetTypeID(object) } != CFStringGetTypeID() {
        return None;
    }
    // SAFETY: `object` is a CFString.
    let length = unsafe { CFStringGetLength(object) };
    let range = Range {
        location: 0,
        length,
    };
    let mut size = 0;
    // SAFETY: `object` is a CFString of `length` UTF-16 units; a null buffer only asks for the
    // size of the UTF-8, written to `size`.
    unsafe { CFStringGetBytes(object, range, UTF8, 0, 0, ptr::null_mut(), 0, &raw mut size) };
    let mut buffer = vec![0; usize::try_from(size).ok()?];
    let mut used = 0;
    // SAFETY: as above, and `buffer` holds the `size` bytes asked for.
    unsafe {
        CFStringGetBytes(
            object,
            range,
            UTF8,
            0,
            0,
            buffer.as_mut_ptr(),
            size,
            &raw mut used,
        )
    };
    buffer.truncate(usize::try_from(used).ok()?);
    String::from_utf8(buffer).ok()
}

/// The values in `array`, or none when it is not an array. They live as long as `array`.
///
/// # Safety
///
/// `array` is a Core Foundation object that lives until the call returns.
pub(super) unsafe fn array_values(array: Object) -> Vec<Object> {
    // SAFETY: the caller promises a live object.
    if unsafe { CFGetTypeID(array) } != CFArrayGetTypeID() {
        return Vec::new();
    }
    // SAFETY: `array` is a CFArray.
    let count = unsafe { CFArrayGetCount(array) };
    let mut values = Vec::new();
    for index in 0..count {
        // SAFETY: `index` is below the array's count.
        values.push(unsafe { CFArrayGetValueAtIndex(array, index) });
    }
    values
}

/// The value for `key` in `dictionary`, or `None` when it is not a dictionary or lacks the key.
/// The value lives as long as `dictionary`.
///
/// # Safety
///
/// `dictionary` and `key` are Core Foundation objects that live until the call returns.
pub(super) unsafe fn dictionary_value(dictionary: Object, key: Object) -> Option<Object> {
    // SAFETY: the caller promises a live object.
    if unsafe { CFGetTypeID(dictionary) } != CFDictionaryGetTypeID() {
        return None;
    }
    // SAFETY: `dictionary` is a CFDictionary, and the caller promises a live key.
    let value = unsafe { CFDictionaryGetValue(dictionary, key) };
    (!value.is_null()).then_some(value)
}

/// The number in `object`, or `None` when it is not a number or does not fit an `i32`.
///
/// # Safety
///
/// `object` is a Core Foundation object that lives until the call returns.
pub(super) unsafe fn i32_value(object: Object) -> Option<i32> {
    // SAFETY: the caller promises a live object.
    if unsafe { CFGetTypeID(object) } != CFNumberGetTypeID() {
        return None;
    }
    let mut value: i32 = 0;
    // SAFETY: `object` is a CFNumber, and `value` has room for a `kCFNumberSInt32Type`.
    let exact = unsafe { CFNumberGetValue(object, SINT32, (&raw mut value).cast()) };
    (exact != 0).then_some(value)
}

/// The bytes in `object`, or `None` when it is not a `CFData`. They live as long as `object`.
///
/// # Safety
///
/// `object` is a Core Foundation object that lives until the call returns.
pub(super) unsafe fn data_bytes(object: Object) -> Option<*const u8> {
    // SAFETY: the caller promises a live object.
    if unsafe { CFGetTypeID(object) } != CFDataGetTypeID() {
        return None;
    }
    // SAFETY: `object` is a CFData.
    let bytes = unsafe { CFDataGetBytePtr(object) };
    (!bytes.is_null()).then_some(bytes)
}

/// # Safety
///
/// `object` is a Core Foundation object that lives until the call returns.
pub(super) unsafe fn has_type(object: Object, type_id: usize) -> bool {
    // SAFETY: the caller promises a live object.
    unsafe { CFGetTypeID(object) == type_id }
}

/// # Safety
///
/// `first` and `second` are Core Foundation objects that live until the call returns.
pub(super) unsafe fn equal(first: Object, second: Object) -> bool {
    // SAFETY: the caller promises two live objects.
    unsafe { CFEqual(first, second) != 0 }
}

/// A dictionary with one entry, which retains `key` and `value`.
///
/// # Safety
///
/// `key` and `value` are Core Foundation objects that live until the call returns.
pub(super) unsafe fn dictionary(key: Object, value: Object) -> io::Result<Owned> {
    let keys = [key];
    let values = [value];
    // SAFETY: `keys` and `values` hold one live object each, and the callbacks are the ones
    // Core Foundation defines for its own objects.
    let dictionary = unsafe {
        CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    // SAFETY: a Create function hands over the reference it returns.
    unsafe { Owned::new(dictionary) }.ok_or_else(|| io::Error::other("cannot make a dictionary"))
}
