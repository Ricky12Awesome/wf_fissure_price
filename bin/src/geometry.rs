use std::env;
use std::process::Command;

use lib::config::{Geometry, GeometryMethod};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct HyprWindow {
    pub at: [u32; 2],
    pub size: [u32; 2],
}

impl From<HyprWindow> for Geometry {
    fn from(
        HyprWindow {
            at: [x, y],
            size: [width, height],
        }: HyprWindow,
    ) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

pub fn hyprland_impl() -> anyhow::Result<HyprWindow> {
    let cmd = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()?;

    let output = serde_json::from_slice(&cmd.stdout)?;

    Ok(output)
}

pub fn custom_impl(cmd: &str) -> anyhow::Result<Geometry> {
    let words = shell_words::split(cmd)?;
    let Some((cmd, args)) = words.split_first() else {
        return Err(anyhow::anyhow!("the geometry command is empty"));
    };

    let cmd = Command::new(cmd).args(args).output()?;
    let stdout = String::from_utf8(cmd.stdout)?;
    let segments = stdout
        .trim()
        .split(",")
        .map(str::trim)
        .map(|segment| segment.parse::<u32>())
        .collect::<Result<Vec<_>, _>>()?;

    if segments.len() != 4 {
        return Err(anyhow::anyhow!(
            "wrong number of segments, must be: x, y, width, height"
        ));
    }

    Ok(Geometry {
        x: segments[0],
        y: segments[1],
        width: segments[2],
        height: segments[3],
    })
}

fn detect() -> GeometryMethod {
    let Ok(xdg_current_desktop) = env::var("XDG_CURRENT_DESKTOP") else {
        return GeometryMethod::Unknown;
    };

    let xdg_current_desktop = xdg_current_desktop.to_lowercase();

    match xdg_current_desktop.as_str() {
        "hyprland" => GeometryMethod::Hyprland,
        "sway" => GeometryMethod::Sway,
        "kde" => GeometryMethod::Kde,
        "gnome" => GeometryMethod::Gnome,
        _ => GeometryMethod::Unknown,
    }
}

pub fn get_active_window_geometry(method: &GeometryMethod) -> anyhow::Result<Geometry> {
    match method {
        GeometryMethod::Auto => get_active_window_geometry(&detect()),
        GeometryMethod::Hyprland => hyprland_impl().map(Into::into),
        GeometryMethod::Sway | GeometryMethod::Kde | GeometryMethod::Gnome => {
            Err(anyhow::anyhow!("Currently Unsupported"))
        }
        GeometryMethod::Unknown => Err(anyhow::anyhow!(
            "Unknown desktop, try static or command method"
        )),
        GeometryMethod::Static(geometry) => Ok(*geometry),
        GeometryMethod::Command(command) => custom_impl(command),
    }
}
