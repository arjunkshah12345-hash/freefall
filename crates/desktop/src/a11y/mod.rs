//! Accessibility trees. A failure here is an empty element list, not a snapshot error.

use freefall_core::{Element, Rect};
use std::time::Instant;

pub struct Tree {
    pub app: String,
    pub window: String,
    pub anchor: Option<Rect>,
    pub elements: Vec<Element>,
}

pub struct A11y {
    inner: std::sync::Mutex<Session>,
}

impl A11y {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(Session::new()),
        }
    }

    pub fn read(&self, deadline: Instant, screens: &[Rect]) -> Tree {
        match self.inner.lock() {
            Ok(mut g) => g.read(deadline, screens),
            Err(_) => Tree {
                app: String::new(),
                window: String::new(),
                anchor: None,
                elements: Vec::new(),
            },
        }
    }

    pub fn refresh(&self, id: u32) -> anyhow::Result<Rect> {
        self.inner
            .lock()
            .map_err(|_| anyhow::anyhow!("accessibility lock"))?
            .refresh(id)
    }

    pub fn try_press(&self, id: u32) -> bool {
        self.inner.lock().map(|g| g.try_press(id)).unwrap_or(false)
    }

    pub fn trusted(&self) -> bool {
        trusted()
    }

    pub fn prompt(&self) {
        prompt();
    }
}

pub fn screen_ok() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::screen_ok()
    }
    #[cfg(not(target_os = "macos"))]
    {
        crate::shot::displays_present()
    }
}

pub fn request_screen() {
    #[cfg(target_os = "macos")]
    macos::request_screen();
}

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "windows")]
use windows as backend;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod backend {
    use super::*;
    pub struct Session;
    impl Session {
        pub fn new() -> Self {
            Self
        }
        pub fn read(&mut self, _: Instant, _: &[Rect]) -> Tree {
            Tree {
                app: String::new(),
                window: String::new(),
                anchor: None,
                elements: Vec::new(),
            }
        }
        pub fn refresh(&self, _: u32) -> anyhow::Result<Rect> {
            anyhow::bail!("element is gone")
        }
        pub fn try_press(&self, _: u32) -> bool {
            false
        }
    }
    pub fn trusted() -> bool {
        false
    }
    pub fn prompt() {}
}

use backend::{prompt, trusted, Session};
