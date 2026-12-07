//! 屏幕身份与模型层（M1-1）。
//! 身份键 = 设备实例段（父实例+UID），稳定；显示器 ID 段会随 DisplayLink 重枚举变化，仅作展示。
//! 不用会变的 GDI 名，也不用含显示器 ID 的完整路径做键。

use anyhow::Result;

/// 从设备路径提取稳定身份键（设备实例段）。
/// 路径形如 `\\?\DISPLAY#<MonitorID>#<Instance>#<GUID>`，取第 3 段（Instance）。
pub fn instance_key(device_path: &str) -> Option<String> {
    let inst = device_path.split('#').nth(2)?;
    if inst.is_empty() {
        None
    } else {
        Some(inst.to_string())
    }
}

/// 显示器硬件 ID 段（可变，仅展示用）。
pub fn monitor_id(device_path: &str) -> String {
    device_path.split('#').nth(1).unwrap_or("").to_string()
}

/// 统一身份键：优先设备实例段；无设备路径时回退到 adapter+target（会话内稳定）。
/// 覆盖 Miracast / 虚拟显示器 / 部分 USB 显卡等没有 monitor device path 的情况。
pub fn screen_key(device_path: &str, adapter_low: u32, adapter_high: i32, target_id: u32) -> String {
    if let Some(k) = instance_key(device_path) {
        return k;
    }
    format!("t:{:08X}{:08X}:{}", adapter_high as u32, adapter_low, target_id)
}

/// 一块屏幕的稳定模型。
#[derive(Debug, Clone, serde::Serialize)]
pub struct Screen {
    pub id: String, // 实例段身份键（稳定）
    pub monitor_id: String,
    pub friendly_name: String,
    pub device_path: String,
    pub adapter_low: u32,
    pub adapter_high: i32,
    pub source_id: u32,
    pub target_id: u32,
    pub active: bool,
    pub available: bool,
    pub tech: i32,
    pub refresh: (u32, u32),
    pub resolution: Option<(u32, u32)>,
    pub position: Option<(i32, i32)>,
    pub is_primary: bool,
}

/// 枚举所有唯一屏幕（按目标实例段去重），活动屏带位置/分辨率/主屏标记。
#[cfg(windows)]
pub fn enumerate_screens() -> Result<Vec<Screen>> {
    use crate::topology::{query_all, target_name_and_path};
    use std::collections::HashMap;
    use windows::Win32::Devices::Display::DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;

    let t = query_all()?;
    let mut map: HashMap<String, Screen> = HashMap::new();
    for p in &t.paths {
        let (friendly, dp) = target_name_and_path(p.targetInfo.adapterId, p.targetInfo.id);
        // 无设备路径时不再丢弃，回退用 adapter+target 作为身份
        let id = screen_key(
            &dp,
            p.targetInfo.adapterId.LowPart,
            p.targetInfo.adapterId.HighPart,
            p.targetInfo.id,
        );
        let active = (p.flags & 1) != 0;
        let available = p.targetInfo.targetAvailable.as_bool();
        // 过滤幻影组合：既不可用又未活动，说明该 target 实际不存在
        if !available && !active {
            continue;
        }

        let mut position = None;
        let mut resolution = None;
        if active {
            for m in &t.modes {
                if m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                    && m.id == p.sourceInfo.id
                    && m.adapterId.LowPart == p.sourceInfo.adapterId.LowPart
                    && m.adapterId.HighPart == p.sourceInfo.adapterId.HighPart
                {
                    let s = unsafe { m.Anonymous.sourceMode };
                    position = Some((s.position.x, s.position.y));
                    resolution = Some((s.width, s.height));
                    break;
                }
            }
        }

        let entry = map.entry(id.clone()).or_insert_with(|| Screen {
            id: id.clone(),
            monitor_id: monitor_id(&dp),
            friendly_name: friendly.clone(),
            device_path: dp.clone(),
            adapter_low: p.targetInfo.adapterId.LowPart,
            adapter_high: p.targetInfo.adapterId.HighPart,
            source_id: p.sourceInfo.id,
            target_id: p.targetInfo.id,
            active: false,
            available,
            tech: p.targetInfo.outputTechnology.0,
            refresh: (
                p.targetInfo.refreshRate.Numerator,
                p.targetInfo.refreshRate.Denominator,
            ),
            resolution: None,
            position: None,
            is_primary: false,
        });
        if active {
            entry.active = true;
            entry.source_id = p.sourceInfo.id;
            entry.position = position;
            entry.resolution = resolution;
            entry.is_primary = position == Some((0, 0));
            if !friendly.is_empty() {
                entry.friendly_name = friendly.clone();
            }
        }
        entry.available = entry.available || available;
    }
    let mut out: Vec<Screen> = map.into_values().collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[cfg(not(windows))]
pub fn enumerate_screens() -> Result<Vec<Screen>> {
    anyhow::bail!("M1: enumerate_screens 仅 Windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    const GUID: &str = "{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    #[test]
    fn instance_key_extracts_instance() {
        let p = format!("\\\\?\\DISPLAY#RTK1560#7&8816458&0&UID256#{GUID}");
        assert_eq!(instance_key(&p).as_deref(), Some("7&8816458&0&UID256"));
    }

    #[test]
    fn instance_key_stable_across_monitor_id_change() {
        // M0-5 实测：DisplayLink 重枚举 RTK1560 -> DLM0000，实例段不变
        let a = format!("\\\\?\\DISPLAY#RTK1560#7&8816458&0&UID256#{GUID}");
        let b = format!("\\\\?\\DISPLAY#DLM0000#7&8816458&0&UID256#{GUID}");
        assert_eq!(instance_key(&a), instance_key(&b));
    }

    #[test]
    fn instance_key_distinct_per_output() {
        let cforce = format!("\\\\?\\DISPLAY#RTK1560#5&3d11fbf&0&UID4352#{GUID}");
        let hdmi = format!("\\\\?\\DISPLAY#LEN67C1#5&3d11fbf&0&UID4356#{GUID}");
        assert_ne!(instance_key(&cforce), instance_key(&hdmi));
    }

    #[test]
    fn instance_key_empty_or_missing() {
        assert_eq!(instance_key(""), None);
        let p = format!("\\\\?\\DISPLAY#RTK1560##{GUID}");
        assert_eq!(instance_key(&p), None);
    }

    #[test]
    fn screen_key_falls_back_without_device_path() {
        let k = screen_key("", 0x1234, 0, 42);
        assert_eq!(k, "t:0000000000001234:42");
        // 相同 adapter+target 稳定
        assert_eq!(k, screen_key("", 0x1234, 0, 42));
        // 不同 target 不冲突
        assert_ne!(k, screen_key("", 0x1234, 0, 43));
    }

    #[test]
    fn screen_key_prefers_instance() {
        let p = format!("\\\\?\\DISPLAY#RTK1560#7&8816458&0&UID256#{GUID}");
        assert_eq!(screen_key(&p, 1, 0, 2), "7&8816458&0&UID256");
    }
}
