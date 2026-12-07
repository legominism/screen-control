//! 布局快照/恢复（M1-2）。
//! 按稳定实例段保存每屏位置+分辨率+主屏，唤醒/插拔/开关屏后恢复排列与分辨率。

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// 一块屏的布局项（身份键=实例段）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayoutEntry {
    pub id: String,
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    pub is_primary: bool,
}

/// 布局快照。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LayoutSnapshot {
    pub entries: Vec<LayoutEntry>,
}

/// 捕获当前活动屏布局（位置+分辨率+主屏）。
#[cfg(windows)]
pub fn capture_layout() -> Result<LayoutSnapshot> {
    let screens = crate::enumerate_screens()?;
    let entries = screens
        .iter()
        .filter(|s| s.active)
        .filter_map(|s| {
            s.position.map(|(x, y)| {
                let (w, h) = s.resolution.unwrap_or((0, 0));
                LayoutEntry { id: s.id.clone(), x, y, w, h, is_primary: s.is_primary }
            })
        })
        .collect();
    Ok(LayoutSnapshot { entries })
}

/// 保存布局到 JSON 文件。
pub fn save_layout(snap: &LayoutSnapshot, file: &str) -> Result<()> {
    std::fs::write(file, serde_json::to_string_pretty(snap)?)?;
    Ok(())
}

/// 从 JSON 文件加载布局。
pub fn load_layout(file: &str) -> Result<LayoutSnapshot> {
    Ok(serde_json::from_str(&std::fs::read_to_string(file)?)?)
}

/// 恢复布局：把当前活动拓扑的源模式位置+分辨率按实例段匹配设为快照值，提权应用。
#[cfg(windows)]
pub fn restore_layout(snap: &LayoutSnapshot) -> Result<()> {
    use crate::screen::screen_key;
    use crate::topology::{apply_fallback, query_active, target_device_path};
    use std::collections::HashMap;
    use windows::Win32::Devices::Display::DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;

    let map: HashMap<&str, (i32, i32, u32, u32)> = snap
        .entries
        .iter()
        .map(|e| (e.id.as_str(), (e.x, e.y, e.w, e.h)))
        .collect();
    let mut t = query_active()?;

    // (adapterLow, adapterHigh, sourceId, x, y, w, h)
    let mut mods: Vec<(u32, i32, u32, i32, i32, u32, u32)> = Vec::new();
    for p in &t.paths {
        if (p.flags & 1) == 0 {
            continue;
        }
        let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
        let id = screen_key(
            &dp,
            p.targetInfo.adapterId.LowPart,
            p.targetInfo.adapterId.HighPart,
            p.targetInfo.id,
        );
        if let Some(&(x, y, w, h)) = map.get(id.as_str()) {
            mods.push((
                p.sourceInfo.adapterId.LowPart,
                p.sourceInfo.adapterId.HighPart,
                p.sourceInfo.id,
                x, y, w, h,
            ));
        }
    }
    for m in t.modes.iter_mut() {
        if m.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            continue;
        }
        for &(al, ah, sid, x, y, w, h) in &mods {
            if m.id == sid && m.adapterId.LowPart == al && m.adapterId.HighPart == ah {
                m.Anonymous.sourceMode.position.x = x;
                m.Anonymous.sourceMode.position.y = y;
                if w > 0 && h > 0 {
                    m.Anonymous.sourceMode.width = w;
                    m.Anonymous.sourceMode.height = h;
                }
            }
        }
    }
    apply_fallback(&t)
}

#[cfg(not(windows))]
pub fn capture_layout() -> Result<LayoutSnapshot> {
    anyhow::bail!("M1: capture_layout 仅 Windows")
}

#[cfg(not(windows))]
pub fn restore_layout(_snap: &LayoutSnapshot) -> Result<()> {
    anyhow::bail!("M1: restore_layout 仅 Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_serde_roundtrip() {
        let snap = LayoutSnapshot {
            entries: vec![
                LayoutEntry { id: "4&266b6994&0&UID8388688".into(), x: 0, y: 0, w: 2560, h: 1600, is_primary: true },
                LayoutEntry { id: "7&8816458&0&UID256".into(), x: -2583, y: -1080, w: 1920, h: 1080, is_primary: false },
            ],
        };
        let json = serde_json::to_string(&snap).unwrap();
        let back: LayoutSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(snap, back);
    }

    #[test]
    fn layout_backward_compat_no_wh() {
        // 旧格式无 w/h，serde default 补 0
        let json = r#"{"entries":[{"id":"a","x":1,"y":2,"is_primary":false}]}"#;
        let snap: LayoutSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(snap.entries[0].w, 0);
        assert_eq!(snap.entries[0].x, 1);
    }
}
