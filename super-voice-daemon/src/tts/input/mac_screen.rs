// SPDX-License-Identifier: GPL-3.0-only
//! The Mac's half of [`super::screen_text`]: Accessibility's selected text,
//! the general pasteboard, and ⌘C as a key press.
//!
//! Accessibility is called through its C functions, since none of the crates
//! the daemon builds binds them. The pasteboard goes through `objc2-app-kit`,
//! and the key press is made the way the typing code makes its own
//! (`output::keyboard::enigo_backend`).

use super::screen_text::Screen;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSString};
use std::ffi::c_void;
use std::ptr::NonNull;

/// A Core Foundation object, `CFTypeRef`.
type CFTypeRef = *const c_void;

/// `kAXErrorSuccess`.
const AX_SUCCESS: i32 = 0;

/// How long Accessibility waits on an app before giving up. Its default is
/// six seconds, longer than the daemon waits for the whole read.
const AX_TIMEOUT_SECS: f32 = 1.0;

/// `kVK_ANSI_C`: the C key, where it is on a US keyboard.
const KEY_C: u16 = 0x08;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    /// `AXUIElementRef AXUIElementCreateSystemWide(void)`. The caller owns
    /// the element.
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    /// `AXError AXUIElementSetMessagingTimeout(AXUIElementRef, float)`. Set on
    /// the system-wide element, it is the timeout for every element.
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, timeout_in_seconds: f32) -> i32;
    /// `AXError AXUIElementCopyAttributeValue(AXUIElementRef, CFStringRef,
    /// CFTypeRef *)`. On success the caller owns the value.
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// `void CFRelease(CFTypeRef)`.
    fn CFRelease(object: CFTypeRef);
    /// `CFTypeID CFGetTypeID(CFTypeRef)`.
    fn CFGetTypeID(object: CFTypeRef) -> usize;
    /// `CFTypeID CFStringGetTypeID(void)`.
    fn CFStringGetTypeID() -> usize;
}

/// A Core Foundation object this code owns a reference to, released when
/// dropped.
struct Owned(NonNull<c_void>);

impl Owned {
    /// Take the reference to `object` that a create or copy function gave
    /// the caller. `None` for null.
    fn new(object: CFTypeRef) -> Option<Self> {
        NonNull::new(object.cast_mut()).map(Self)
    }

    const fn get(&self) -> CFTypeRef {
        self.0.as_ptr().cast_const()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `self` owns one reference to a live object (see `new`).
        unsafe {
            CFRelease(self.get());
        }
    }
}

/// `element`'s attribute `name`, if it has one.
fn attribute(element: &Owned, name: &str) -> Option<Owned> {
    let name_string = NSString::from_str(name);
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: `element` is a live `AXUIElement`. An `NSString` is a
    // `CFString` (toll-free bridged), and `name_string` outlives the call.
    // `value` is a valid place for the answer, which the caller then owns.
    let error = unsafe {
        AXUIElementCopyAttributeValue(
            element.get(),
            Retained::as_ptr(&name_string).cast(),
            &raw mut value,
        )
    };
    if error != AX_SUCCESS {
        log::debug!("Accessibility has no {name} here (error {error})");
        return None;
    }
    Owned::new(value)
}

/// A copy of `item`, every type it holds, to put back on the pasteboard
/// once it has been cleared.
fn copy_of(item: &NSPasteboardItem) -> Retained<NSPasteboardItem> {
    let copy = NSPasteboardItem::new();
    for kind in item.types().to_vec() {
        if let Some(data) = item.dataForType(&kind)
            && !copy.setData_forType(&data, &kind)
        {
            log::debug!("Could not keep the clipboard's {kind}");
        }
    }
    copy
}

/// The Mac's screen, as [`super::screen_text`] reads it.
pub(super) struct Desktop;

impl Screen for Desktop {
    type Saved = Vec<Retained<NSPasteboardItem>>;

    fn selected_text(&self) -> Option<String> {
        // SAFETY: no arguments. The element it answers is owned here.
        let system = Owned::new(unsafe { AXUIElementCreateSystemWide() })?;
        // SAFETY: `system` is a live `AXUIElement`.
        let error = unsafe { AXUIElementSetMessagingTimeout(system.get(), AX_TIMEOUT_SECS) };
        if error != AX_SUCCESS {
            log::debug!("Could not shorten Accessibility's timeout (error {error})");
        }
        let focused = attribute(&system, "AXFocusedUIElement")?;
        let selected = attribute(&focused, "AXSelectedText")?;
        // SAFETY: `selected` is a live object.
        if unsafe { CFGetTypeID(selected.get()) != CFStringGetTypeID() } {
            return None;
        }
        // SAFETY: a `CFString` is an `NSString` (toll-free bridged), and
        // `selected` keeps it alive while it is read.
        let text = unsafe { &*selected.get().cast::<NSString>() };
        Some(text.to_string())
    }

    fn secure_input_on(&self) -> bool {
        crate::output::keyboard::secure_input_on()
    }

    fn change_count(&self) -> isize {
        NSPasteboard::generalPasteboard().changeCount()
    }

    fn save_clipboard(&self) -> Self::Saved {
        autoreleasepool(|_| {
            let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() else {
                return Vec::new();
            };
            let mut saved = Vec::new();
            for item in items.to_vec() {
                saved.push(copy_of(&item));
            }
            saved
        })
    }

    fn restore_clipboard(&self, saved: Self::Saved) {
        autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            let _ = pasteboard.clearContents();
            if saved.is_empty() {
                return;
            }
            let objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
                .into_iter()
                .map(ProtocolObject::from_retained)
                .collect();
            if !pasteboard.writeObjects(&NSArray::from_retained_slice(&objects)) {
                log::warn!("Could not put the clipboard back after copying the selection");
            }
        });
    }

    fn clipboard_text(&self) -> Option<String> {
        autoreleasepool(|_| {
            // SAFETY: a constant string AppKit defines, live while it is
            // linked.
            let kind = unsafe { NSPasteboardTypeString };
            NSPasteboard::generalPasteboard()
                .stringForType(kind)
                .as_deref()
                .map(NSString::to_string)
        })
    }

    fn post_copy(&self) -> Result<(), String> {
        use objc2_core_graphics::{CGEvent, CGEventFlags, CGEventTapLocation};

        for key_down in [true, false] {
            let event = CGEvent::new_keyboard_event(None, KEY_C, key_down)
                .ok_or_else(|| "Could not make the key press that copies".to_string())?;
            // ⌘ alone, whatever the user is holding: the read-aloud
            // shortcut's own modifiers may still be down.
            CGEvent::set_flags(Some(&event), CGEventFlags::MaskCommand);
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        Ok(())
    }
}
