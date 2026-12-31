//! iOS glue: soft keyboard bridge (hidden UITextView) and safe-area insets.
#![allow(unexpected_cfgs)]

#[cfg(target_os = "ios")]
mod imp {
    use eframe::egui;
    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ffi::{CStr, CString};

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct CGSize {
        pub w: f64,
        pub h: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct UIEdgeInsets {
        pub top: f64,
        pub left: f64,
        pub bottom: f64,
        pub right: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }
    unsafe impl Encode for UIEdgeInsets {
        const ENCODING: Encoding = Encoding::Struct("UIEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
    }

    const SENTINEL: &str = "  ";

    pub struct Keyboard {
        view: *mut AnyObject,
        shown: bool,
    }

    fn key_window() -> *mut AnyObject {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
            if app.is_null() {
                return std::ptr::null_mut();
            }
            let w: *mut AnyObject = msg_send![app, keyWindow];
            if !w.is_null() {
                return w;
            }
            let windows: *mut AnyObject = msg_send![app, windows];
            if windows.is_null() {
                return std::ptr::null_mut();
            }
            let n: usize = msg_send![windows, count];
            if n == 0 {
                return std::ptr::null_mut();
            }
            msg_send![windows, objectAtIndex: 0usize]
        }
    }

    fn nsstring(s: &str) -> *mut AnyObject {
        let c = CString::new(s).unwrap_or_default();
        unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
    }

    /// Put text on the iOS clipboard (UIPasteboard.generalPasteboard); egui's own clipboard is a no-op on iOS.
    pub fn copy_text(s: &str) {
        unsafe {
            let pb: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
            if !pb.is_null() {
                let _: () = msg_send![pb, setString: nsstring(s)];
            }
        }
    }

    pub fn safe_area() -> UIEdgeInsets {
        let w = key_window();
        if w.is_null() {
            return UIEdgeInsets::default();
        }
        unsafe { msg_send![w, safeAreaInsets] }
    }

    impl Keyboard {
        pub fn new() -> Self {
            Keyboard { view: std::ptr::null_mut(), shown: false }
        }
        fn ensure(&mut self) -> bool {
            if !self.view.is_null() {
                return true;
            }
            let w = key_window();
            if w.is_null() {
                return false;
            }
            unsafe {
                let tv: *mut AnyObject = msg_send![class!(UITextView), alloc];
                let rect = CGRect { origin: CGPoint { x: 0.0, y: -40.0 }, size: CGSize { w: 2.0, h: 2.0 } };
                let tv: *mut AnyObject = msg_send![tv, initWithFrame: rect];
                if tv.is_null() {
                    return false;
                }
                let _: () = msg_send![tv, setAlpha: 0.02f64];
                let _: () = msg_send![tv, setAutocorrectionType: 1isize];
                let _: () = msg_send![tv, setAutocapitalizationType: 0isize];
                let _: () = msg_send![tv, setSpellCheckingType: 1isize];
                let _: () = msg_send![tv, setSmartQuotesType: 1isize];
                let _: () = msg_send![tv, setSmartDashesType: 1isize];
                let _: () = msg_send![tv, setText: nsstring(SENTINEL)];
                let _: () = msg_send![w, addSubview: tv];
                self.view = tv;
            }
            true
        }
        /// Show/hide the keyboard and collect typed text as egui events.
        pub fn update(&mut self, want: bool, events: &mut Vec<egui::Event>) {
            if !self.ensure() {
                return;
            }
            unsafe {
                if want && !self.shown {
                    let _: () = msg_send![self.view, setText: nsstring(SENTINEL)];
                    let _: bool = msg_send![self.view, becomeFirstResponder];
                    self.shown = true;
                } else if !want && self.shown {
                    let _: bool = msg_send![self.view, resignFirstResponder];
                    self.shown = false;
                }
                if !self.shown {
                    return;
                }
                let t: *mut AnyObject = msg_send![self.view, text];
                if t.is_null() {
                    return;
                }
                let p: *const std::os::raw::c_char = msg_send![t, UTF8String];
                if p.is_null() {
                    return;
                }
                let s = CStr::from_ptr(p).to_string_lossy().to_string();
                if s == SENTINEL {
                    return;
                }
                if let Some(rest) = s.strip_prefix(SENTINEL) {
                    for (k, part) in rest.split('\n').enumerate() {
                        if k > 0 {
                            events.push(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
                            events.push(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Default::default() });
                        }
                        if !part.is_empty() {
                            events.push(egui::Event::Text(part.to_string()));
                        }
                    }
                } else {
                    let missing = SENTINEL.chars().count().saturating_sub(s.chars().count()).max(1);
                    for _ in 0..missing {
                        events.push(egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
                        events.push(egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: false, repeat: false, modifiers: Default::default() });
                    }
                }
                let _: () = msg_send![self.view, setText: nsstring(SENTINEL)];
            }
        }
    }
}

#[cfg(target_os = "ios")]
pub use imp::{copy_text, safe_area, Keyboard};

#[cfg(not(target_os = "ios"))]
pub fn copy_text(_s: &str) {}

#[cfg(not(target_os = "ios"))]
pub struct Keyboard;
#[cfg(not(target_os = "ios"))]
impl Keyboard {
    pub fn new() -> Self {
        Keyboard
    }
    pub fn update(&mut self, _want: bool, _events: &mut Vec<egui::Event>) {}
}

/// Safe-area insets in points: (top, left, bottom, right).
pub fn insets() -> (f32, f32, f32, f32) {
    #[cfg(target_os = "ios")]
    {
        let i = safe_area();
        return (i.top as f32, i.left as f32, i.bottom as f32, i.right as f32);
    }
    #[allow(unreachable_code)]
    (0.0, 0.0, 0.0, 0.0)
}

use eframe::egui;
