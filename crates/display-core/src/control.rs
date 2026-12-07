//! 提权 CCD 应用服务 + 两层状态机（M1-3）。
//! 拓扑层：哪些屏启用（实例段键集合）；电源层：DPMS 亮/熄。两层独立。
//! 全关/唤醒只碰电源层；逐屏开关碰拓扑层。应用需提权（本机非管理员改显示被拒）。

use anyhow::Result;
use std::collections::HashSet;

/// 两层期望状态。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DesiredState {
    pub enabled: HashSet<String>, // 实例段键
    pub power_on: bool,           // DPMS 电源层
}

impl DesiredState {
    pub fn with_screen(mut self, id: &str, enabled: bool) -> Self {
        if enabled {
            self.enabled.insert(id.to_string());
        } else {
            self.enabled.remove(id);
        }
        self
    }
}

/// 当前活动屏的实例段键集合。
#[cfg(windows)]
pub fn current_enabled() -> Result<HashSet<String>> {
    Ok(crate::enumerate_screens()?
        .into_iter()
        .filter(|s| s.active)
        .map(|s| s.id)
        .collect())
}

/// 按实例段键集合应用拓扑：只提交 enabled 中可用屏的路径（其余自动摘除）。
/// 关键：每块启用屏分配互不冲突的源(adapter,sourceId)——优先保留当前活动屏的正确源，
/// 新启用的屏选空闲源，避免多屏共用一个源导致模式/位置串扰。保护最后一块活动屏。
#[cfg(windows)]
pub fn apply_enabled(enabled: &HashSet<String>) -> Result<()> {
    use crate::screen::screen_key;
    use crate::topology::{apply_fallback, query_all, target_device_path, RawTopology};
    use std::collections::HashSet as HSet;

    let t = query_all()?;
    let mut chosen: Vec<usize> = Vec::new();
    let mut covered: HSet<String> = HSet::new();
    let mut used_sources: HSet<(u32, i32, u32)> = HSet::new();

    // 第一遍：保留 enabled 中当前活动屏的路径（源/模式正确）
    for (i, p) in t.paths.iter().enumerate() {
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
        if enabled.contains(&id) && !covered.contains(&id) {
            chosen.push(i);
            covered.insert(id);
            used_sources.insert((
                p.sourceInfo.adapterId.LowPart,
                p.sourceInfo.adapterId.HighPart,
                p.sourceInfo.id,
            ));
        }
    }
    // 第二遍：enabled 中当前未活动的屏，选一个源空闲的可用路径
    for id in enabled {
        if covered.contains(id) {
            continue;
        }
        for (i, p) in t.paths.iter().enumerate() {
            if !p.targetInfo.targetAvailable.as_bool() {
                continue;
            }
            let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
            let key = screen_key(
                &dp,
                p.targetInfo.adapterId.LowPart,
                p.targetInfo.adapterId.HighPart,
                p.targetInfo.id,
            );
            if &key != id {
                continue;
            }
            let src = (
                p.sourceInfo.adapterId.LowPart,
                p.sourceInfo.adapterId.HighPart,
                p.sourceInfo.id,
            );
            if used_sources.contains(&src) {
                continue;
            }
            chosen.push(i);
            covered.insert(id.clone());
            used_sources.insert(src);
            break;
        }
    }
    if chosen.is_empty() {
        anyhow::bail!("不能摘除所有屏（至少保留一块活动屏）");
    }
    let mut paths: Vec<_> = chosen
        .iter()
        .map(|&i| {
            let mut p = t.paths[i];
            p.flags |= 1;
            p
        })
        .collect();
    paths.sort_by_key(|p| (p.targetInfo.adapterId.LowPart, p.targetInfo.id));
    let nt = RawTopology { paths, modes: t.modes.clone() };
    apply_fallback(&nt)
}

/// 开关单屏（拓扑层）。
#[cfg(windows)]
pub fn set_screen(id: &str, enabled: bool) -> Result<()> {
    let mut set = current_enabled()?;
    if enabled {
        set.insert(id.to_string());
    } else {
        set.remove(id);
    }
    apply_enabled(&set)
}

/// 应用完整两层期望状态。
#[cfg(windows)]
pub fn apply_desired(state: &DesiredState) -> Result<()> {
    apply_enabled(&state.enabled)?;
    crate::dpms_set(state.power_on)?;
    Ok(())
}

/// 启用所有可用屏幕（一键全开）。
#[cfg(windows)]
pub fn enable_all() -> Result<()> {
    let set: HashSet<String> = crate::enumerate_screens()?
        .into_iter()
        .filter(|s| s.available)
        .map(|s| s.id)
        .collect();
    apply_enabled(&set)
}

/// 捕获完整拓扑主快照（含旋转/分辨率/位置/源），作为开关屏的基准。
#[cfg(windows)]
pub fn capture_master() -> Result<crate::topology::RawTopology> {
    use crate::screen::screen_key;
    use crate::topology::{query_all, target_device_path, RawTopology};
    use std::collections::HashMap;

    let t = query_all()?;
    // 每个 target 选一条代表路径：优先活动路径，其次首个可用路径。
    let mut by_key: HashMap<String, usize> = HashMap::new();
    for (i, p) in t.paths.iter().enumerate() {
        if (p.flags & 1) == 0 {
            continue;
        }
        let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
        let k = screen_key(&dp, p.targetInfo.adapterId.LowPart, p.targetInfo.adapterId.HighPart, p.targetInfo.id);
        by_key.entry(k).or_insert(i);
    }
    for (i, p) in t.paths.iter().enumerate() {
        if !p.targetInfo.targetAvailable.as_bool() {
            continue;
        }
        let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
        let k = screen_key(&dp, p.targetInfo.adapterId.LowPart, p.targetInfo.adapterId.HighPart, p.targetInfo.id);
        by_key.entry(k).or_insert(i);
    }

    let mut paths = Vec::new();
    for &i in by_key.values() {
        let mut p = t.paths[i];
        if (p.flags & 1) == 0 {
            // 非活动路径不指定模式，交给 best-mode 逻辑
            p.sourceInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
            p.targetInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
        }
        paths.push(p);
    }
    paths.sort_by_key(|p| (p.targetInfo.adapterId.LowPart, p.targetInfo.id));
    Ok(RawTopology { paths, modes: t.modes.clone() })
}

/// 在主快照上开关某屏（只改该路径启用标志，其余旋转/模式/位置原样保留），应用并回写主快照。
#[cfg(windows)]
pub fn master_set_screen(
    master: &mut crate::topology::RawTopology,
    id: &str,
    enabled: bool,
) -> Result<()> {
    use crate::screen::screen_key;
    use crate::topology::{apply_fallback, target_device_path};
    let mut hit = false;
    for p in master.paths.iter_mut() {
        let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
        let key = screen_key(
            &dp,
            p.targetInfo.adapterId.LowPart,
            p.targetInfo.adapterId.HighPart,
            p.targetInfo.id,
        );
        if key == id {
            if enabled {
                p.flags |= 1;
            } else {
                p.flags &= !1u32;
            }
            hit = true;
        }
    }
    if !hit {
        anyhow::bail!("主快照中未找到屏幕 {id}");
    }
    if !master.paths.iter().any(|p| (p.flags & 1) != 0) {
        anyhow::bail!("不能摘除所有屏（至少保留一块活动屏）");
    }
    apply_fallback(master)
}

/// 主快照上全部启用（一键全开），应用。
#[cfg(windows)]
pub fn master_enable_all(master: &mut crate::topology::RawTopology) -> Result<()> {
    use crate::topology::apply_fallback;
    for p in master.paths.iter_mut() {
        p.flags |= 1;
    }
    apply_fallback(master)
}

#[cfg(not(windows))]
pub fn current_enabled() -> Result<HashSet<String>> {
    anyhow::bail!("M1: 仅 Windows")
}
#[cfg(not(windows))]
pub fn apply_enabled(_enabled: &HashSet<String>) -> Result<()> {
    anyhow::bail!("M1: 仅 Windows")
}
#[cfg(not(windows))]
pub fn set_screen(_id: &str, _enabled: bool) -> Result<()> {
    anyhow::bail!("M1: 仅 Windows")
}
#[cfg(not(windows))]
pub fn apply_desired(_state: &DesiredState) -> Result<()> {
    anyhow::bail!("M1: 仅 Windows")
}
#[cfg(not(windows))]
pub fn enable_all() -> Result<()> {
    anyhow::bail!("M1: 仅 Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desired_state_add_remove() {
        let s = DesiredState::default()
            .with_screen("a", true)
            .with_screen("b", true);
        assert!(s.enabled.contains("a") && s.enabled.contains("b"));
        let s = s.with_screen("a", false);
        assert!(!s.enabled.contains("a") && s.enabled.contains("b"));
    }

    #[test]
    fn desired_state_power_independent() {
        let s = DesiredState { power_on: false, ..DesiredState::default().with_screen("a", true) };
        assert!(!s.power_on && s.enabled.contains("a"));
    }
}
