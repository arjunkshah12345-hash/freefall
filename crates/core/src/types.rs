//! Shared contract between the agent core, the OS layer and the app. Keep it small.
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// All coordinates are global logical points (the space the OS input APIs use), never image pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
impl Rect { pub fn center(&self) -> (f64, f64) { (self.x + self.w / 2.0, self.y + self.h / 2.0) } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Element {
    /// Valid only for the snapshot that produced it.
    pub id: u32,
    /// Normalised: button, link, textfield, checkbox, menuitem, tab, text, image, ...
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub rect: Rect,
    pub enabled: bool,
    pub focused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Image { #[serde(skip)] pub jpeg: Vec<u8>, pub width: u32, pub height: u32 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub app: String,
    pub window: String,
    /// Display containing the focused window.
    pub screen: Rect,
    pub elements: Vec<Element>,
    /// Covers exactly `screen`; map image px -> points with screen.w / image.width.
    pub image: Option<Image>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target { Element(u32), Point(f64, f64) }

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction { Up, Down, Left, Right }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Action {
    Click { target: Target }, DoubleClick { target: Target }, RightClick { target: Target },
    Hover { target: Target }, Drag { from: Target, to: Target },
    Type { text: String },
    /// "mod" = cmd on macOS, ctrl elsewhere. e.g. "mod+shift+s", "enter".
    Key { combo: String },
    Scroll { target: Option<Target>, direction: Direction, amount: u32 },
    Open { app: String }, Url { url: String }, Wait { ms: u64 },
    // Handled by the agent / UI; never passed to Desktop::perform:
    Look, Point { target: Target, label: String }, Say { text: String },
    Ask { question: String }, Confirm { reason: String }, Done { summary: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Permissions { pub accessibility: bool, pub screen: bool, pub notes: Vec<String> }

/// Blocking; the agent calls it through spawn_blocking.
pub trait Desktop: Send + Sync + 'static {
    fn snapshot(&self, want_image: bool) -> anyhow::Result<Snapshot>;
    /// Element ids refer to the latest snapshot. Must error (not click) if the element has vanished.
    fn perform(&self, action: &Action) -> anyhow::Result<()>;
    /// Physical (not synthetic) mouse movement or double-Escape since `t`.
    fn user_took_over(&self, t: Instant) -> bool;
    fn permissions(&self) -> Permissions;
    /// Trigger OS permission prompts.
    fn request_permissions(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speed { Careful, Default, Fastest }

/// UI/voice -> agent
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Command {
    /// Final instruction. Mid-task it steers the running task instead of starting a new one.
    Say { text: String },
    /// Live transcript while the user is still speaking; may start harmless first steps.
    Partial { text: String },
    Approve { id: u64, allow: bool },
    Stop, Reset, SetSpeed { speed: Speed },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status { Idle, Thinking, Acting, Waiting }

/// agent -> UI
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Status { status: Status },
    /// `rect` is where it happened, for the overlay cursor.
    Action { action: Action, label: String, rect: Option<Rect> },
    Point { rect: Rect, label: String },
    Say { text: String }, Ask { question: String },
    Approval { id: u64, reason: String, action: Option<Action> },
    Stopped { reason: String }, Done { summary: String }, Error { message: String },
    Metrics { actions: u32, elapsed_ms: u64, first_action_ms: Option<u64> },
}
