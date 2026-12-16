//! macOS Accessibility. Positions are already global with a top-left origin, like the input APIs.

use std::ffi::c_void;
use std::time::Instant;

use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
use core_foundation::base::{CFGetTypeID, CFRelease, CFRetain, CFTypeID, CFTypeRef, TCFType};
use core_foundation::boolean::{CFBoolean, CFBooleanRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use freefall_core::{Element, Rect};

use crate::pure::{ax_role, on_screen, MAX_ELEMENTS};

use super::Tree;

type Ax = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
    fn AXUIElementCreateSystemWide() -> Ax;
    fn AXUIElementCopyAttributeValue(el: Ax, attr: CFStringRef, value: *mut CFTypeRef) -> i32;
    fn AXUIElementCopyActionNames(el: Ax, names: *mut CFArrayRef) -> i32;
    fn AXUIElementCopyMultipleAttributeValues(
        el: Ax,
        attrs: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(el: Ax, attr: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementPerformAction(el: Ax, action: CFStringRef) -> i32;
    fn AXValueGetTypeID() -> CFTypeID;
    fn AXValueGetValue(value: CFTypeRef, typ: u32, out: *mut c_void) -> u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> u8;
    fn CGRequestScreenCaptureAccess() -> u8;
}

const AX_CGPOINT: u32 = 1;
const AX_CGSIZE: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct CgPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CgSize {
    w: f64,
    h: f64,
}

pub struct Session {
    /// Retained AXUIElement refs. Index 0 is element id 1.
    handles: Vec<Ax>,
}

// AXUIElement is a retained CF object. The pointer itself is !Send, but every use goes
// through the mutex in A11y, and CFRetain/CFRelease are safe across threads.
unsafe impl Send for Session {}

impl Session {
    pub fn new() -> Self {
        Self {
            handles: Vec::new(),
        }
    }

    pub fn read(&mut self, deadline: Instant, screens: &[Rect]) -> Tree {
        self.clear();
        let mut tree = Tree {
            app: String::new(),
            window: String::new(),
            anchor: None,
            elements: Vec::new(),
        };
        unsafe {
            let system = AXUIElementCreateSystemWide();
            if system.is_null() {
                return tree;
            }
            let Some(app) = copy_element(system, "AXFocusedApplication") else {
                release(system);
                return tree;
            };
            let manual = CFString::from_static_string("AXManualAccessibility");
            let yes = CFBoolean::true_value();
            AXUIElementSetAttributeValue(app, manual.as_concrete_TypeRef(), yes.as_CFTypeRef());

            tree.app = copy_string(app, "AXTitle").unwrap_or_default();
            let window = copy_element(app, "AXFocusedWindow");
            if let Some(window) = window {
                tree.window = copy_string(window, "AXTitle").unwrap_or_default();
                if let Some(rect) = frame(window) {
                    tree.anchor = Some(rect);
                }
            }
            let mut walk = Walk {
                deadline,
                screens,
                elements: Vec::new(),
                handles: Vec::new(),
                seen: Vec::new(),
            };
            if let Some(window) = window {
                walk.node(window, 0);
                release(window);
            }
            if let Some(bar) = copy_element(app, "AXMenuBar") {
                walk.node(bar, 0);
                release(bar);
            }
            if let Some(focused) = copy_element(system, "AXFocusedUIElement") {
                walk.menus_above(focused);
                release(focused);
            }
            release(app);
            release(system);
            tree.elements = walk.elements;
            self.handles = walk.handles;
        }
        tree
    }

    pub fn refresh(&self, id: u32) -> anyhow::Result<Rect> {
        let el = self.el(id)?;
        unsafe { frame(el) }.ok_or_else(|| anyhow::anyhow!("element is gone"))
    }

    pub fn try_press(&self, id: u32) -> bool {
        let Ok(el) = self.el(id) else { return false };
        unsafe {
            let mut names: CFArrayRef = std::ptr::null();
            if AXUIElementCopyActionNames(el, &mut names) != 0 || names.is_null() {
                return false;
            }
            let n = CFArrayGetCount(names);
            let mut press = false;
            for i in 0..n {
                let item = CFArrayGetValueAtIndex(names, i);
                if item.is_null() {
                    continue;
                }
                let s = CFString::wrap_under_get_rule(item as CFStringRef);
                if s.to_string() == "AXPress" {
                    press = true;
                    break;
                }
            }
            CFRelease(names as CFTypeRef);
            if !press {
                return false;
            }
            let action = CFString::from_static_string("AXPress");
            AXUIElementPerformAction(el, action.as_concrete_TypeRef()) == 0
        }
    }

    fn el(&self, id: u32) -> anyhow::Result<Ax> {
        self.handles
            .get(
                id.checked_sub(1)
                    .ok_or_else(|| anyhow::anyhow!("element is gone"))? as usize,
            )
            .copied()
            .filter(|p| !p.is_null())
            .ok_or_else(|| anyhow::anyhow!("element is gone"))
    }

    fn clear(&mut self) {
        for el in self.handles.drain(..) {
            release(el);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.clear();
    }
}

struct Walk<'a> {
    deadline: Instant,
    screens: &'a [Rect],
    elements: Vec<Element>,
    handles: Vec<Ax>,
    seen: Vec<usize>,
}

impl Walk<'_> {
    unsafe fn node(&mut self, el: Ax, depth: u8) {
        if el.is_null()
            || depth > 14
            || Instant::now() > self.deadline
            || self.elements.len() >= MAX_ELEMENTS
        {
            return;
        }
        let addr = el as usize;
        if self.seen.contains(&addr) {
            return;
        }
        self.seen.push(addr);
        let info = attrs(el);
        if let Some(info) = info {
            if let Some(rect) = info.rect {
                let top = Rect { x: rect.0, y: rect.1, w: rect.2, h: rect.3 };
                if on_screen(&top, self.screens) && emit(&info.role, &info.name) {
                    let id = self.handles.len() as u32 + 1;
                    self.handles.push(retain(el));
                    self.elements.push(Element {
                        id,
                        role: ax_role(&info.role),
                        name: info.name,
                        value: info.value,
                        rect: top,
                        enabled: info.enabled,
                        focused: info.focused,
                    });
                }
            }
        }
        if Instant::now() > self.deadline || self.elements.len() >= MAX_ELEMENTS {
            return;
        }
        for child in children(el) {
            self.node(child, depth + 1);
            release(child);
        }
    }

    /// Open menus and sheets are often parents of the focused element, outside the window tree.
    unsafe fn menus_above(&mut self, start: Ax) {
        let mut cur = retain(start);
        for _ in 0..8 {
            if Instant::now() > self.deadline {
                break;
            }
            let role = copy_string(cur, "AXRole").unwrap_or_default();
            if role == "AXMenu" || role == "AXSheet" {
                self.node(cur, 0);
            }
            let Some(parent) = copy_element(cur, "AXParent") else {
                break;
            };
            release(cur);
            cur = parent;
            let parent_role = copy_string(cur, "AXRole").unwrap_or_default();
            if parent_role == "AXApplication" || parent_role == "AXWindow" {
                break;
            }
        }
        release(cur);
    }
}

struct Info {
    role: String,
    name: String,
    value: Option<String>,
    rect: Option<(f64, f64, f64, f64)>,
    enabled: bool,
    focused: bool,
}

fn emit(role: &str, name: &str) -> bool {
    match role {
        "AXGroup"
        | "AXScrollArea"
        | "AXSplitter"
        | "AXSplitGroup"
        | "AXLayoutArea"
        | "AXLayoutItem"
        | "AXUnknown"
        | "AXApplication"
        | "AXWindow"
        | "AXSheet"
        | "AXMenu"
        | "AXMenuBar"
        | "AXList"
        | "AXOutline"
        | "AXTable"
        | "AXScrollBar"
        | "AXToolbar"
        | "AXWebArea"
        | "AXBrowser"
        | "AXTabGroup"
        | "AXGrowArea"
        | "AXMatte"
        | "AXHandle"
        | "AXValueIndicator"
        | "AXBusyIndicator"
        | "AXProgressIndicator"
        | "AXRow"
        | "AXColumn"
        | "AXLevelIndicator" => false,
        "AXStaticText" | "AXImage" | "AXHeading" | "AXCell" => !name.is_empty(),
        "" => false,
        _ => true,
    }
}

unsafe fn attrs(el: Ax) -> Option<Info> {
    let names = [
        CFString::from_static_string("AXRole"),
        CFString::from_static_string("AXTitle"),
        CFString::from_static_string("AXDescription"),
        CFString::from_static_string("AXValue"),
        CFString::from_static_string("AXPosition"),
        CFString::from_static_string("AXSize"),
        CFString::from_static_string("AXEnabled"),
        CFString::from_static_string("AXFocused"),
    ];
    let arr = core_foundation::array::CFArray::from_CFTypes(&names);
    let mut values: CFArrayRef = std::ptr::null();
    let err = AXUIElementCopyMultipleAttributeValues(el, arr.as_concrete_TypeRef(), 0, &mut values);
    if err != 0 || values.is_null() {
        return Some(fallback_attrs(el));
    }
    let get = |i: isize| {
        if i < CFArrayGetCount(values) {
            CFArrayGetValueAtIndex(values, i)
        } else {
            std::ptr::null()
        }
    };
    let role = cf_string(get(0)).unwrap_or_default();
    let title = cf_string(get(1)).unwrap_or_default();
    let desc = cf_string(get(2)).unwrap_or_default();
    let value = if role == "AXSecureTextField" {
        None
    } else {
        crate::pure::element_value(false, cf_string(get(3)))
    };
    let pos = cf_point(get(4));
    let size = cf_size(get(5));
    let enabled = cf_bool(get(6)).unwrap_or(true);
    let focused = cf_bool(get(7)).unwrap_or(false);
    CFRelease(values as CFTypeRef);
    let name = if !title.is_empty() { title } else { desc };
    let rect = match (pos, size) {
        (Some((x, y)), Some((w, h))) if w > 0.5 && h > 0.5 => Some((x, y, w, h)),
        _ => None,
    };
    Some(Info {
        role,
        name,
        value,
        rect,
        enabled,
        focused,
    })
}

unsafe fn fallback_attrs(el: Ax) -> Info {
    let role = copy_string(el, "AXRole").unwrap_or_default();
    let title = copy_string(el, "AXTitle").unwrap_or_default();
    let desc = copy_string(el, "AXDescription").unwrap_or_default();
    let value = if role == "AXSecureTextField" {
        None
    } else {
        crate::pure::element_value(false, copy_string(el, "AXValue"))
    };
    let pos = copy_value(el, "AXPosition").and_then(|v| unsafe { cf_point(v) });
    let size = copy_value(el, "AXSize").and_then(|v| unsafe { cf_size(v) });
    let name = if !title.is_empty() { title } else { desc };
    let rect = match (pos, size) {
        (Some((x, y)), Some((w, h))) if w > 0.5 && h > 0.5 => Some((x, y, w, h)),
        _ => None,
    };
    Info {
        role,
        name,
        value,
        rect,
        enabled: true,
        focused: false,
    }
}

unsafe fn children(el: Ax) -> Vec<Ax> {
    let Some(arr) = copy_value(el, "AXChildren") else {
        return Vec::new();
    };
    if arr.is_null() {
        return Vec::new();
    }
    let n = CFArrayGetCount(arr as CFArrayRef);
    let mut out = Vec::with_capacity(n.max(0) as usize);
    for i in 0..n {
        let item = CFArrayGetValueAtIndex(arr as CFArrayRef, i);
        if !item.is_null() {
            out.push(retain(item as Ax));
        }
    }
    CFRelease(arr);
    out
}

unsafe fn frame(el: Ax) -> Option<Rect> {
    let pos = copy_value(el, "AXPosition").and_then(|v| unsafe { cf_point(v) })?;
    let size = copy_value(el, "AXSize").and_then(|v| unsafe { cf_size(v) })?;
    if size.0 < 0.5 || size.1 < 0.5 {
        return None;
    }
    Some(Rect { x: pos.0, y: pos.1, w: size.0, h: size.1 })
}

unsafe fn copy_value(el: Ax, name: &str) -> Option<CFTypeRef> {
    let attr = CFString::new(name);
    let mut out: CFTypeRef = std::ptr::null();
    if AXUIElementCopyAttributeValue(el, attr.as_concrete_TypeRef(), &mut out) != 0 || out.is_null()
    {
        None
    } else {
        Some(out)
    }
}

unsafe fn copy_string(el: Ax, name: &str) -> Option<String> {
    let v = copy_value(el, name)?;
    let s = cf_string(v);
    CFRelease(v);
    s
}

unsafe fn copy_element(el: Ax, name: &str) -> Option<Ax> {
    let v = copy_value(el, name)?;
    Some(v as Ax)
}

unsafe fn is_type(v: CFTypeRef, id: CFTypeID) -> bool {
    !v.is_null() && CFGetTypeID(v) == id
}

unsafe fn cf_string(v: CFTypeRef) -> Option<String> {
    if !is_type(v, CFString::type_id()) {
        return None;
    }
    let s = CFString::wrap_under_get_rule(v as CFStringRef);
    let text = s.to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

unsafe fn cf_bool(v: CFTypeRef) -> Option<bool> {
    if !is_type(v, CFBoolean::type_id()) {
        return None;
    }
    let b = CFBoolean::wrap_under_get_rule(v as CFBooleanRef);
    Some(bool::from(b))
}

unsafe fn ax_value(v: CFTypeRef) -> bool {
    is_type(v, AXValueGetTypeID())
}

unsafe fn cf_point(v: CFTypeRef) -> Option<(f64, f64)> {
    if !ax_value(v) {
        return None;
    }
    let mut p = CgPoint { x: 0.0, y: 0.0 };
    if AXValueGetValue(v, AX_CGPOINT, &mut p as *mut CgPoint as *mut c_void) == 0 {
        return None;
    }
    Some((p.x, p.y))
}

unsafe fn cf_size(v: CFTypeRef) -> Option<(f64, f64)> {
    if !ax_value(v) {
        return None;
    }
    let mut s = CgSize { w: 0.0, h: 0.0 };
    if AXValueGetValue(v, AX_CGSIZE, &mut s as *mut CgSize as *mut c_void) == 0 {
        return None;
    }
    Some((s.w, s.h))
}

fn retain(el: Ax) -> Ax {
    unsafe { CFRetain(el as CFTypeRef) as Ax }
}

fn release(el: Ax) {
    if !el.is_null() {
        unsafe { CFRelease(el as CFTypeRef) }
    }
}

pub fn trusted() -> bool {
    unsafe { AXIsProcessTrustedWithOptions(std::ptr::null()) != 0 }
}

pub fn prompt() {
    let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
    let val = CFBoolean::true_value();
    let dict: CFDictionary<CFString, CFBoolean> = CFDictionary::from_CFType_pairs(&[(key, val)]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef()) };
}

pub fn screen_ok() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() != 0 }
}

pub fn request_screen() {
    unsafe {
        CGRequestScreenCaptureAccess();
    }
}
