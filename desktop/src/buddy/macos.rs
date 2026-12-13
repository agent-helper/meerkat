use std::ffi::{CString, c_char, c_void};
use std::ptr::{self, NonNull};

use super::{Event, Sender, display_text};

type Callback = unsafe extern "C" fn(*mut c_void, u64, i32, *const u8, usize);

unsafe extern "C" {
    fn meerkat_buddy_create(callback: Callback, context: *mut c_void) -> *mut c_void;
    fn meerkat_buddy_destroy(handle: *mut c_void);
    fn meerkat_buddy_select(
        handle: *mut c_void,
        identifier: *const c_char,
        searching: bool,
        pairing: bool,
    ) -> u64;
    fn meerkat_buddy_is_current(handle: *mut c_void, generation: u64) -> bool;
    fn meerkat_buddy_handshake_done(handle: *mut c_void, generation: u64);
    fn meerkat_buddy_reset(handle: *mut c_void, generation: u64);
    fn meerkat_buddy_write(handle: *mut c_void, generation: u64, bytes: *const u8, length: usize);
}

unsafe extern "C" fn receive(
    context: *mut c_void,
    generation: u64,
    event: i32,
    bytes: *const u8,
    length: usize,
) {
    // CoreBluetooth calls on the main queue. The adapter copies bytes before returning
    // and stops callbacks before releasing the sender in Native::drop.
    let sender = unsafe { &*context.cast::<Sender>() };
    let bytes = if length == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(bytes, length) }
    };
    let string = || String::from_utf8_lossy(bytes).into_owned();
    let event = match event {
        0 => Event::Status(string()),
        1 => {
            let Some((id, name)) = std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| text.split_once('\n'))
            else {
                return;
            };
            Event::Found(id.to_owned(), display_text(name))
        }
        2 => Event::Subscribed,
        3 => Event::Bytes(bytes.to_vec()),
        4 => Event::Disconnected(string()),
        5 => Event::Name(display_text(&string())),
        _ => return,
    };
    sender.send(generation, event);
}

pub(super) struct Native {
    handle: NonNull<c_void>,
    _sender: Box<Sender>,
}

impl Native {
    pub(super) fn new(sender: Sender) -> Self {
        let mut sender = Box::new(sender);
        let handle = unsafe { meerkat_buddy_create(receive, (&mut *sender as *mut Sender).cast()) };
        Self {
            handle: NonNull::new(handle).expect("CoreBluetooth adapter allocation"),
            _sender: sender,
        }
    }
    pub(super) fn select(&self, identifier: Option<&str>, searching: bool, pairing: bool) -> u64 {
        let identifier = identifier.and_then(|id| CString::new(id).ok());
        unsafe {
            meerkat_buddy_select(
                self.handle.as_ptr(),
                identifier.as_ref().map_or(ptr::null(), |id| id.as_ptr()),
                searching,
                pairing,
            )
        }
    }

    pub(super) fn is_current(&self, generation: u64) -> bool {
        unsafe { meerkat_buddy_is_current(self.handle.as_ptr(), generation) }
    }

    pub(super) fn handshake_done(&self, generation: u64) {
        unsafe { meerkat_buddy_handshake_done(self.handle.as_ptr(), generation) };
    }

    pub(super) fn reset(&self, generation: u64) {
        unsafe { meerkat_buddy_reset(self.handle.as_ptr(), generation) };
    }

    pub(super) fn write(&self, generation: u64, data: &[u8]) {
        unsafe { meerkat_buddy_write(self.handle.as_ptr(), generation, data.as_ptr(), data.len()) };
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { meerkat_buddy_destroy(self.handle.as_ptr()) };
    }
}
