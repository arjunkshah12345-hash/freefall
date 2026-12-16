//! Open an app or an allow-listed URL. Arguments never pass through a shell.

use std::process::{Command, Stdio};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use std::path::PathBuf;

use crate::pure::allowed_url;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use crate::pure::best_fuzzy;
#[cfg(target_os = "linux")]
use crate::pure::desktop_name;

pub fn open_app(name: &str) -> anyhow::Result<()> {
    let name = name.trim();
    if name.is_empty() {
        anyhow::bail!("empty app name");
    }
    #[cfg(target_os = "macos")]
    {
        spawn(Command::new("open").args(["-a", name]))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let path =
            find_lnk(name).ok_or_else(|| anyhow::anyhow!("no Start menu shortcut for {name}"))?;
        spawn(Command::new("explorer.exe").arg(path))?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        let id =
            find_desktop(name).ok_or_else(|| anyhow::anyhow!("no .desktop entry for {name}"))?;
        spawn(Command::new("gtk-launch").arg(id))?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = name;
        anyhow::bail!("open app is not implemented on this OS");
    }
}

pub fn open_url(raw: &str) -> anyhow::Result<()> {
    let url =
        allowed_url(raw).ok_or_else(|| anyhow::anyhow!("url must be http, https, or mailto"))?;
    #[cfg(target_os = "macos")]
    {
        spawn(Command::new("open").arg(url))?;
    }
    #[cfg(target_os = "windows")]
    {
        spawn(Command::new("explorer.exe").arg(url))?;
    }
    #[cfg(target_os = "linux")]
    {
        spawn(Command::new("xdg-open").arg(url))?;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = url;
        anyhow::bail!("open url is not implemented on this OS");
    }
    Ok(())
}

fn spawn(cmd: &mut Command) -> anyhow::Result<()> {
    let status = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        anyhow::bail!("launch exited {status}")
    }
}

#[cfg(target_os = "windows")]
fn find_lnk(query: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(p) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(p) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for dir in dirs {
        collect_lnk(&dir, &mut found);
    }
    let labels: Vec<&str> = found.iter().map(|(_, n)| n.as_str()).collect();
    let i = best_fuzzy(query, &labels)?;
    Some(found[i].0.clone())
}

#[cfg(target_os = "windows")]
fn collect_lnk(dir: &std::path::Path, out: &mut Vec<(PathBuf, String)>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk(&path, out);
            continue;
        }
        if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            != Some(true)
        {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
        if let Some(stem) = stem {
            out.push((path, stem));
        }
    }
}

#[cfg(target_os = "linux")]
fn find_desktop(query: &str) -> Option<String> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&home).join(".local/share"));
        dirs.push(data.join("applications"));
    }
    let extra =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for part in extra.split(':') {
        if !part.is_empty() {
            dirs.push(PathBuf::from(part).join("applications"));
        }
    }
    let mut found: Vec<(String, String)> = Vec::new();
    for dir in dirs {
        collect_desktop(&dir, &mut found);
    }
    let labels: Vec<&str> = found.iter().map(|(_, n)| n.as_str()).collect();
    let i = best_fuzzy(query, &labels)?;
    Some(found[i].0.clone())
}

#[cfg(target_os = "linux")]
fn collect_desktop(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_desktop(&path, out);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        if file_name.is_empty() {
            continue;
        }
        let label = desktop_name(&text).unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_string()
        });
        out.push((file_name, label));
    }
}
