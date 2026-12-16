//! Windows UI Automation. COM objects are created per call; only runtime ids are stored.

use std::time::Instant;

use freefall_core::{Element, Rect};
use uiautomation::core::{UIAutomation, UICacheRequest, UIElement};
use uiautomation::patterns::{UIInvokePattern, UIPatternType, UIValuePattern};
use uiautomation::types::{ControlType, TreeScope, UIProperty};

use crate::pure::{on_screen, split_window_title, MAX_ELEMENTS};

use super::Tree;

pub struct Session {
    ids: Vec<Vec<i32>>,
}

impl Session {
    pub fn new() -> Self {
        Self { ids: Vec::new() }
    }

    pub fn read(&mut self, deadline: Instant, screens: &[Rect]) -> Tree {
        self.ids.clear();
        let mut tree = Tree {
            app: String::new(),
            window: String::new(),
            anchor: None,
            elements: Vec::new(),
        };
        let Ok(auto) = UIAutomation::new() else {
            return tree;
        };
        let Ok(cache) = cache_request(&auto) else {
            return tree;
        };
        let Ok(focused) = auto.get_focused_element() else {
            return tree;
        };
        let window = top_window(&auto, focused);
        let title = window.get_name().unwrap_or_default();
        let pid = window.get_process_id().ok();
        let (app, window_title) = split_window_title(&title);
        // Programs choose their own titles, so safety checks need the name of the actual program.
        tree.app = pid.and_then(program).unwrap_or(app);
        tree.window = window_title;
        if let Ok(bounds) = window.get_bounding_rectangle() {
            tree.anchor = uia_rect(bounds);
        }
        if let Ok(cached) = window.build_updated_cache(&cache) {
            walk(
                &cached,
                deadline,
                screens,
                &mut tree.elements,
                &mut self.ids,
            );
        }
        if tree.elements.len() < MAX_ELEMENTS && Instant::now() < deadline {
            if let Ok(root) = auto.get_root_element() {
                if let Ok(walker) = auto.get_control_view_walker() {
                    if let Some(kids) = walker.get_children(&root) {
                        for kid in kids {
                            if Instant::now() > deadline || tree.elements.len() >= MAX_ELEMENTS {
                                break;
                            }
                            let kind = kid.get_control_type().unwrap_or(ControlType::Custom);
                            // Open menus and dialogs of this program. Other windows may be covered by this one.
                            let related = kind == ControlType::Menu
                                || kind == ControlType::Window && pid.is_some() && kid.get_process_id().ok() == pid;
                            if !related {
                                continue;
                            }
                            if kid.is_offscreen().unwrap_or(false) {
                                continue;
                            }
                            if let Ok(cached) = kid.build_updated_cache(&cache) {
                                walk(
                                    &cached,
                                    deadline,
                                    screens,
                                    &mut tree.elements,
                                    &mut self.ids,
                                );
                            }
                        }
                    }
                }
            }
        }
        tree
    }

    pub fn refresh(&self, id: u32) -> anyhow::Result<Rect> {
        let want = self
            .ids
            .get(
                id.checked_sub(1)
                    .ok_or_else(|| anyhow::anyhow!("element is gone"))? as usize,
            )
            .ok_or_else(|| anyhow::anyhow!("element is gone"))?;
        let el = find(want)?;
        let bounds = el
            .get_bounding_rectangle()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let rect = uia_rect(bounds).ok_or_else(|| anyhow::anyhow!("element is gone"))?;
        if rect.w < 1.0 || rect.h < 1.0 {
            anyhow::bail!("element is gone");
        }
        Ok(rect)
    }

    pub fn try_press(&self, id: u32) -> bool {
        let Some(want) = self.ids.get(id.wrapping_sub(1) as usize) else {
            return false;
        };
        let Ok(el) = find(want) else { return false };
        el.get_pattern::<UIInvokePattern>()
            .and_then(|p| p.invoke())
            .is_ok()
    }
}

fn find(want: &[i32]) -> anyhow::Result<UIElement> {
    let auto = UIAutomation::new().map_err(|e| anyhow::anyhow!("{e}"))?;
    let cache = cache_request(&auto)?;
    let focused = auto
        .get_focused_element()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let window = top_window(&auto, focused);
    if let Ok(cached) = window.build_updated_cache(&cache) {
        if let Some(hit) = search(&cached, want, 0) {
            return Ok(hit);
        }
    }
    anyhow::bail!("element is gone")
}

fn search(el: &UIElement, want: &[i32], depth: u8) -> Option<UIElement> {
    if depth > 16 {
        return None;
    }
    if el.get_runtime_id().ok().as_deref() == Some(want) {
        return Some(el.clone());
    }
    if let Ok(kids) = el.get_cached_children() {
        for kid in kids {
            if let Some(hit) = search(&kid, want, depth + 1) {
                return Some(hit);
            }
        }
    }
    None
}

fn cache_request(auto: &UIAutomation) -> anyhow::Result<UICacheRequest> {
    let cache = auto
        .create_cache_request()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    for prop in [
        UIProperty::Name,
        UIProperty::ControlType,
        UIProperty::BoundingRectangle,
        UIProperty::IsEnabled,
        UIProperty::HasKeyboardFocus,
        UIProperty::IsOffscreen,
        UIProperty::IsPassword,
        UIProperty::RuntimeId,
    ] {
        cache
            .add_property(prop)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let _ = cache.add_pattern(UIPatternType::Value);
    let _ = cache.add_pattern(UIPatternType::Invoke);
    cache
        .set_tree_scope(TreeScope::Subtree)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Ok(filter) = auto.get_control_view_condition() {
        let _ = cache.set_tree_filter(filter);
    }
    Ok(cache)
}

fn top_window(auto: &UIAutomation, start: UIElement) -> UIElement {
    let Ok(walker) = auto.get_control_view_walker() else {
        return start;
    };
    let mut cur = start;
    let mut window = None;
    for _ in 0..64 {
        if cur.get_control_type().ok() == Some(ControlType::Window) {
            window = Some(cur.clone());
        }
        match walker.get_parent(&cur) {
            Ok(parent) => cur = parent,
            Err(_) => break,
        }
    }
    window.unwrap_or(cur)
}

fn walk(
    el: &UIElement,
    deadline: Instant,
    screens: &[Rect],
    out: &mut Vec<Element>,
    ids: &mut Vec<Vec<i32>>,
) {
    if out.len() >= MAX_ELEMENTS || Instant::now() > deadline {
        return;
    }
    let kind = el.get_cached_control_type().unwrap_or(ControlType::Custom);
    let name = el.get_cached_name().unwrap_or_default();
    let off = el.is_cached_offscreen().unwrap_or(false);
    if !off {
        if let Some(rect) = el.get_cached_bounding_rectangle().ok().and_then(uia_rect) {
            if on_screen(&rect, screens) && emit(kind, &name) {
                if let Some(rid) = el.get_runtime_id().ok().filter(|rid| !ids.contains(rid)) {
                    let id = ids.len() as u32 + 1;
                    let password = el.is_cached_password().unwrap_or(false);
                    let value = crate::pure::element_value(
                        password,
                        if password { None } else { text_value(el, kind) },
                    );
                    ids.push(rid);
                    out.push(Element {
                        id,
                        role: crate::pure::element_role(&role_of(kind), password),
                        name,
                        value,
                        rect,
                        enabled: el.is_cached_enabled().unwrap_or(true),
                        focused: el.has_cached_keyboard_focus().unwrap_or(false),
                    });
                }
            }
        }
    }
    if let Ok(kids) = el.get_cached_children() {
        for kid in kids {
            walk(&kid, deadline, screens, out, ids);
        }
    }
}

fn text_value(el: &UIElement, kind: ControlType) -> Option<String> {
    match kind {
        ControlType::Edit | ControlType::Document | ControlType::ComboBox => el
            .get_cached_pattern::<UIValuePattern>()
            .or_else(|_| el.get_pattern::<UIValuePattern>())
            .and_then(|p| p.get_cached_value().or_else(|_| p.get_value()))
            .ok()
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn emit(kind: ControlType, name: &str) -> bool {
    match kind {
        ControlType::Pane
        | ControlType::Window
        | ControlType::Group
        | ControlType::Custom
        | ControlType::ToolBar
        | ControlType::StatusBar
        | ControlType::ScrollBar
        | ControlType::Thumb
        | ControlType::TitleBar
        | ControlType::Separator
        | ControlType::MenuBar
        | ControlType::Menu => false,
        ControlType::Text | ControlType::Image => !name.is_empty(),
        _ => true,
    }
}

fn role_of(kind: ControlType) -> String {
    match kind {
        ControlType::Button | ControlType::SplitButton => "button",
        ControlType::Hyperlink => "link",
        ControlType::Edit | ControlType::Document | ControlType::ComboBox => "textfield",
        ControlType::CheckBox => "checkbox",
        ControlType::RadioButton => "radiobutton",
        ControlType::MenuItem => "menuitem",
        ControlType::Tab | ControlType::TabItem => "tab",
        ControlType::Text => "text",
        ControlType::Image => "image",
        ControlType::Slider => "slider",
        ControlType::ListItem | ControlType::TreeItem | ControlType::DataItem => "listitem",
        other => return format!("{other:?}").to_ascii_lowercase(),
    }
    .to_string()
}

fn uia_rect(r: uiautomation::types::Rect) -> Option<Rect> {
    let w = r.get_width();
    let h = r.get_height();
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(Rect {
        x: r.get_left() as f64,
        y: r.get_top() as f64,
        w: w as f64,
        h: h as f64,
    })
}

/// File name of a process's program, without ".exe".
fn program(pid: u32) -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn QueryFullProcessImageNameW(process: *mut std::ffi::c_void, flags: u32, name: *mut u16, len: *mut u32) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }
    const QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        let process = OpenProcess(QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok
    };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    Some(std::path::Path::new(&path).file_stem()?.to_string_lossy().into_owned())
}

pub fn trusted() -> bool {
    UIAutomation::new().is_ok()
}

pub fn prompt() {}
