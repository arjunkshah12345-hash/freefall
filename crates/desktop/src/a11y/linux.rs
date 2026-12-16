//! Linux AT-SPI over zbus. The bus uses async-io, so the walk runs on pollster, not tokio.

use std::future::Future;
use std::pin::Pin;
use std::time::Instant;

use atspi::connection::set_session_accessibility;
use atspi::connection::AccessibilityConnection;
use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
use atspi::proxy::proxy_ext::ProxyExt;
use atspi::zbus::names::{BusName, UniqueName};
use atspi::zbus::proxy::CacheProperties;
use atspi::zbus::zvariant::ObjectPath;
use atspi::{CoordType, ObjectRefOwned, State};
use freefall_core::{Element, Rect};

use crate::pure::{on_screen, role_from_label, MAX_ELEMENTS};

use super::Tree;

pub struct Session {
    ids: Vec<(String, String)>,
    space: Space,
}

/// How to turn what an app reports into global coordinates.
#[derive(Clone, Copy, PartialEq)]
enum Space {
    Screen,
    /// GTK4 reports every screen position as 0,0, so add the window's own position to window coordinates.
    Window { x: f64, y: f64 },
    /// Wayland doesn't say where windows are. Controls can be pressed, but not pointed at.
    Unknown,
}

impl Session {
    pub fn new() -> Self {
        Self { ids: Vec::new(), space: Space::Screen }
    }

    pub fn read(&mut self, deadline: Instant, screens: &[Rect]) -> Tree {
        self.ids.clear();
        pollster::block_on(async {
            let Ok(bus) = AccessibilityConnection::new().await else {
                return Tree {
                    app: String::new(),
                    window: String::new(),
                    anchor: None,
                    elements: Vec::new(),
                };
            };
            let conn = bus.connection();
            let Ok(root) = bus.root_accessible_on_registry().await else {
                return Tree {
                    app: String::new(),
                    window: String::new(),
                    anchor: None,
                    elements: Vec::new(),
                };
            };
            let mut tree = Tree {
                app: String::new(),
                window: String::new(),
                anchor: None,
                elements: Vec::new(),
            };
            let apps = root.get_children().await.unwrap_or_default();
            // Only windows carry the Active state, so look at every app's windows.
            // GTK4 windows often don't set it at all; then X11 knows which one is active.
            let wanted = active_window().map(|w| w.title).filter(|t| !t.is_empty());
            let mut chosen = None;
            'apps: for app_ref in &apps {
                let Some(app) = open(conn, app_ref).await else {
                    continue;
                };
                for child_ref in app.get_children().await.unwrap_or_default() {
                    let Some(child) = open(conn, &child_ref).await else {
                        continue;
                    };
                    let role = child.get_role().await.map(|r| r.name().to_string()).unwrap_or_default();
                    if !matches!(role.as_str(), "frame" | "window" | "dialog") {
                        continue;
                    }
                    let active = match &wanted {
                        Some(title) => child.name().await.is_ok_and(|name| name == *title),
                        None => child.get_state().await.is_ok_and(|s| s.contains(State::Active)),
                    };
                    let flagged = wanted.is_some() && child.get_state().await.is_ok_and(|s| s.contains(State::Active));
                    if active || flagged || chosen.is_none() {
                        chosen = Some((app.clone(), child));
                    }
                    if active {
                        break 'apps;
                    }
                }
            }
            let Some((app, frame)) = chosen else { return tree };
            tree.app = app.name().await.unwrap_or_default();
            let children = app.get_children().await.unwrap_or_default();
            let frame = Some(frame);
            if let Some(frame) = &frame {
                self.space = space(frame).await;
            }
            if let Some(frame) = &frame {
                tree.window = frame.name().await.unwrap_or_default();
                tree.anchor = extents(frame, self.space).await;
            }
            let mut walk = Walk {
                deadline,
                screens,
                space: self.space,
                elements: Vec::new(),
                ids: Vec::new(),
            };
            if let Some(frame) = &frame {
                walk.node(conn, frame, 0).await;
            }
            for child_ref in &children {
                if Instant::now() > deadline || walk.elements.len() >= MAX_ELEMENTS {
                    break;
                }
                let Ok(child) = child_ref.as_accessible_proxy(conn).await else {
                    continue;
                };
                let role = child
                    .get_role()
                    .await
                    .map(|r| r.name().to_string())
                    .unwrap_or_default();
                if role == "menu bar" || role == "menu" || role == "popup menu" {
                    walk.node(conn, &child, 0).await;
                }
            }
            tree.elements = walk.elements;
            self.ids = walk.ids;
            tree
        })
    }

    pub fn refresh(&self, id: u32) -> anyhow::Result<Rect> {
        let (name, path) = self
            .ids
            .get(
                id.checked_sub(1)
                    .ok_or_else(|| anyhow::anyhow!("element is gone"))? as usize,
            )
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("element is gone"))?;
        if self.space == Space::Unknown {
            anyhow::bail!("Wayland doesn't reveal where this control is. Use the keyboard or a point on the screenshot instead");
        }
        pollster::block_on(async {
            let bus = AccessibilityConnection::new()
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let acc = proxy(bus.connection(), &name, &path).await?;
            let rect = extents(&acc, self.space)
                .await
                .ok_or_else(|| anyhow::anyhow!("element is gone"))?;
            if rect.w < 1.0 || rect.h < 1.0 {
                anyhow::bail!("element is gone");
            }
            Ok(rect)
        })
    }

    pub fn try_press(&self, id: u32) -> bool {
        let Some((name, path)) = self.ids.get(id.wrapping_sub(1) as usize).cloned() else {
            return false;
        };
        pollster::block_on(async {
            let Ok(bus) = AccessibilityConnection::new().await else {
                return false;
            };
            let Ok(acc) = proxy(bus.connection(), &name, &path).await else {
                return false;
            };
            let Ok(proxies) = acc.proxies().await else {
                return false;
            };
            // A text field's action is "activate", which submits the form. A click only means focus.
            if acc.get_state().await.is_ok_and(|s| s.contains(State::Editable)) {
                let Ok(component) = proxies.component().await else {
                    return false;
                };
                return component.grab_focus().await.unwrap_or(false);
            }
            let Ok(action) = proxies.action().await else {
                return false;
            };
            let n = action.n_actions().await.unwrap_or(0);
            if n <= 0 {
                return false;
            }
            action.do_action(0).await.unwrap_or(false)
        })
    }
}

struct Walk<'a> {
    deadline: Instant,
    screens: &'a [Rect],
    space: Space,
    elements: Vec<Element>,
    ids: Vec<(String, String)>,
}

impl Walk<'_> {
    fn node<'a>(
        &'a mut self,
        conn: &'a atspi::zbus::Connection,
        acc: &'a AccessibleProxy<'_>,
        depth: u8,
    ) -> Pin<Box<dyn Future<Output = ()> + 'a>> {
        Box::pin(async move {
            if depth > 12 || Instant::now() > self.deadline || self.elements.len() >= MAX_ELEMENTS {
                return;
            }
            let role_name = acc
                .get_role()
                .await
                .map(|r| r.name().to_string())
                .unwrap_or_default();
            let states = acc.get_state().await.unwrap_or_default();
            let showing = states.contains(State::Showing) || states.contains(State::Visible);
            let defunct = states.contains(State::Defunct);
            let name = acc.name().await.unwrap_or_default();
            let role_name = if states.contains(State::Editable) && role_name == "text" {
                "entry".to_string()
            } else {
                role_name
            };
            if showing && !defunct {
                if let Some(rect) = extents(acc, self.space).await {
                    if on_screen(&rect, self.screens) && emit(&role_name, &name) {
                        if let Some(key) = identity(acc) {
                            let value = if role_name == "password text" {
                                None
                            } else if matches!(role_name.as_str(), "entry" | "text") {
                                crate::pure::element_value(false, text_of(acc).await)
                            } else {
                                None
                            };
                            let id = self.ids.len() as u32 + 1;
                            self.ids.push(key);
                            self.elements.push(Element {
                                id,
                                role: role_from_label(&role_name),
                                name,
                                value,
                                rect,
                                enabled: states.contains(State::Enabled)
                                    || states.contains(State::Sensitive),
                                focused: states.contains(State::Focused),
                            });
                        }
                    }
                }
            }
            if Instant::now() > self.deadline || self.elements.len() >= MAX_ELEMENTS {
                return;
            }
            let kids = acc.get_children().await.unwrap_or_default();
            for kid in kids {
                if Instant::now() > self.deadline || self.elements.len() >= MAX_ELEMENTS {
                    break;
                }
                if let Ok(child) = kid.as_accessible_proxy(conn).await {
                    Box::pin(self.node(conn, &child, depth + 1)).await;
                }
            }
        })
    }
}

fn emit(role: &str, name: &str) -> bool {
    match role {
        "application" | "frame" | "window" | "dialog" | "panel" | "filler" | "section"
        | "scroll pane" | "layered pane" | "root pane" | "viewport" | "menu bar" | "menu"
        | "popup menu" | "tool bar" | "status bar" | "separator" | "page tab list" | "grouping"
        | "unknown" | "invalid" => false,
        "label" | "static" | "heading" | "paragraph" | "text" | "image" | "icon" | "canvas" => {
            !name.is_empty()
        }
        "" => false,
        _ => true,
    }
}

async fn space(frame: &AccessibleProxy<'_>) -> Space {
    let origin = active_window().map(|w| (w.x, w.y));
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && origin.is_none() {
        return Space::Unknown;
    }
    let at_zero = extents(frame, Space::Screen).await.is_none_or(|r| r.x == 0.0 && r.y == 0.0);
    match origin {
        Some((x, y)) if at_zero && (x, y) != (0.0, 0.0) => Space::Window { x, y },
        _ => Space::Screen,
    }
}

struct ActiveWindow {
    title: String,
    /// Top left of the content, without the shadow GTK draws around it.
    x: f64,
    y: f64,
}

/// The active window according to X11. None on Wayland, except for XWayland apps.
fn active_window() -> Option<ActiveWindow> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &str| Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom);
    let cardinals = |win, prop, kind| -> Option<Vec<u32>> {
        let reply = conn.get_property(false, win, prop, kind, 0, 4).ok()?.reply().ok()?;
        let values = reply.value32()?.collect();
        Some(values)
    };
    let win = *cardinals(root, atom("_NET_ACTIVE_WINDOW")?, AtomEnum::WINDOW)?.first()?;
    if win == 0 {
        return None;
    }
    let at = conn.translate_coordinates(win, root, 0, 0).ok()?.reply().ok()?;
    let (left, top) = match cardinals(win, atom("_GTK_FRAME_EXTENTS")?, AtomEnum::CARDINAL).as_deref() {
        Some([left, _, top, _]) => (*left, *top),
        _ => (0, 0),
    };
    let title = conn.get_property(false, win, atom("_NET_WM_NAME")?, atom("UTF8_STRING")?, 0, 1024).ok()?.reply().ok()?;
    Some(ActiveWindow {
        title: String::from_utf8_lossy(&title.value).into_owned(),
        x: at.dst_x as f64 + left as f64,
        y: at.dst_y as f64 + top as f64,
    })
}

async fn extents(acc: &AccessibleProxy<'_>, space: Space) -> Option<Rect> {
    let (kind, dx, dy) = match space {
        Space::Screen => (CoordType::Screen, 0.0, 0.0),
        Space::Window { x, y } => (CoordType::Window, x, y),
        Space::Unknown => (CoordType::Window, 0.0, 0.0),
    };
    let proxies = acc.proxies().await.ok()?;
    let comp = proxies.component().await.ok()?;
    let (x, y, w, h) = comp.get_extents(kind).await.ok()?;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(Rect {
        x: x as f64 + dx,
        y: y as f64 + dy,
        w: w as f64,
        h: h as f64,
    })
}

async fn text_of(acc: &AccessibleProxy<'_>) -> Option<String> {
    let proxies = acc.proxies().await.ok()?;
    let text = proxies.text().await.ok()?;
    // Some toolkits reject a range past the end.
    let len = text.character_count().await.ok()?.min(200);
    let value = text.get_text(0, len).await.ok()?;
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn identity(acc: &AccessibleProxy<'_>) -> Option<(String, String)> {
    let obj = ObjectRefOwned::try_from(acc).ok()?;
    Some((
        obj.name_as_str()?.to_string(),
        obj.path_as_str().to_string(),
    ))
}

async fn open(conn: &atspi::zbus::Connection, obj: &ObjectRefOwned) -> Option<AccessibleProxy<'static>> {
    proxy(conn, obj.name_as_str()?, obj.path_as_str()).await.ok()
}

async fn proxy(
    conn: &atspi::zbus::Connection,
    name: &str,
    path: &str,
) -> anyhow::Result<AccessibleProxy<'static>> {
    let unique = UniqueName::try_from(name.to_owned()).map_err(|e| anyhow::anyhow!("{e}"))?;
    let destination: BusName<'static> = BusName::from(unique);
    let path: ObjectPath<'static> =
        ObjectPath::try_from(path.to_owned()).map_err(|e| anyhow::anyhow!("{e}"))?;
    AccessibleProxy::builder(conn)
        .destination(destination)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .path(path)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn trusted() -> bool {
    pollster::block_on(async { AccessibilityConnection::new().await.is_ok() })
}

pub fn prompt() {
    let _ = pollster::block_on(set_session_accessibility(true));
}
