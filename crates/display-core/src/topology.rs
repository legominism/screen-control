//! Windows CCD 拓扑操作（M0-3）：快照 / 保存 / 摘除单屏 / 恢复。
//!
//! 经验证修正：
//! - 供全部 QDC_ALL_PATHS（含幻影组合）给 SDC_TOPOLOGY_SUPPLIED 会 rc=87。
//! - SDC_TOPOLOGY_SUPPLIED 必须含 SDC_APPLY 或 SDC_VALIDATE，否则 rc=87。
//! - 本机非管理员改显示被拒(rc=5)，需提权；提权后 SDC_USE_SUPPLIED_DISPLAY_CONFIG|SDC_APPLY 成功。
//!
//! 应用路径：仅活动路径(QDC_ONLY_ACTIVE_PATHS) + SDC_USE_SUPPLIED_DISPLAY_CONFIG|SDC_APPLY|SDC_ALLOW_CHANGES（提权运行）。

use anyhow::Result;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::LUID;

/// 原始拓扑快照（POD 结构，可直接字节序列化用于备份/恢复）。
#[derive(Clone)]
pub struct RawTopology {
    pub paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<RawTopology> {
    unsafe {
        let mut np: u32 = 0;
        let mut nm: u32 = 0;
        GetDisplayConfigBufferSizes(flags, &mut np, &mut nm).ok()?;
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); np as usize];
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); nm as usize];
        QueryDisplayConfig(flags, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).ok()?;
        paths.truncate(np as usize);
        modes.truncate(nm as usize);
        Ok(RawTopology { paths, modes })
    }
}

/// 全部路径（含幻影组合，仅用于枚举/诊断）。
pub fn query_all() -> Result<RawTopology> {
    query(QDC_ALL_PATHS)
}

/// 仅活动路径（用于应用/快照/恢复，合法且无需管理员）。
pub fn query_active() -> Result<RawTopology> {
    query(QDC_ONLY_ACTIVE_PATHS)
}

/// 取某目标的设备路径（身份识别用）。
pub fn target_device_path(adapter: LUID, id: u32) -> String {
    unsafe {
        let mut name: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        name.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        name.header.adapterId = adapter;
        name.header.id = id;
        let _ = DisplayConfigGetDeviceInfo(&mut name.header);
        crate::utf16z(&name.monitorDevicePath)
    }
}

/// 取某目标的友好名 + 设备路径。
pub fn target_name_and_path(adapter: LUID, id: u32) -> (String, String) {
    unsafe {
        let mut name: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        name.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        name.header.adapterId = adapter;
        name.header.id = id;
        let _ = DisplayConfigGetDeviceInfo(&mut name.header);
        (
            crate::utf16z(&name.monitorFriendlyDeviceName),
            crate::utf16z(&name.monitorDevicePath),
        )
    }
}

/// 应用拓扑：主用 SDC_USE_SUPPLIED_DISPLAY_CONFIG（显式供路径+模式，不依赖数据库、无需管理员）。
pub fn apply_fallback(t: &RawTopology) -> Result<()> {
    let primary = SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES;
    match apply_raw(t, primary) {
        Ok(()) => Ok(()),
        Err(e) => {
            eprintln!("  use_supplied 失败({e:#})，回退 SDC_TOPOLOGY_SUPPLIED");
            apply_raw(t, SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES)
        }
    }
}

fn apply_raw(t: &RawTopology, flags: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
    unsafe {
        let rc = SetDisplayConfig(Some(t.paths.as_slice()), Some(t.modes.as_slice()), flags);
        if rc != 0 {
            anyhow::bail!("SetDisplayConfig 失败 rc={rc}");
        }
    }
    Ok(())
}

/// 在快照中按设备路径 UID 摘除当前激活的目标（清 ACTIVE 位）。返回是否命中。
pub fn disable_by_uid(t: &mut RawTopology, uid: &str) -> bool {
    let needle = format!("UID{uid}");
    let mut hit = false;
    for p in t.paths.iter_mut() {
        if (p.flags & 1) != 0 {
            let dp = target_device_path(p.targetInfo.adapterId, p.targetInfo.id);
            if dp.contains(&needle) {
                p.flags &= !1u32; // 清 DISPLAYCONFIG_PATH_ACTIVE
                hit = true;
            }
        }
    }
    hit
}

/// 字节序列化备份（同机同版本 windows crate，POD 安全）。
pub fn save(t: &RawTopology, file: &str) -> Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(file)?;
    f.write_all(&(t.paths.len() as u32).to_le_bytes())?;
    f.write_all(&(t.modes.len() as u32).to_le_bytes())?;
    unsafe {
        let pb = std::slice::from_raw_parts(
            t.paths.as_ptr() as *const u8,
            t.paths.len() * std::mem::size_of::<DISPLAYCONFIG_PATH_INFO>(),
        );
        f.write_all(pb)?;
        let mb = std::slice::from_raw_parts(
            t.modes.as_ptr() as *const u8,
            t.modes.len() * std::mem::size_of::<DISPLAYCONFIG_MODE_INFO>(),
        );
        f.write_all(mb)?;
    }
    Ok(())
}

/// 从备份恢复拓扑结构。
pub fn load(file: &str) -> Result<RawTopology> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(file)?.read_to_end(&mut buf)?;
    if buf.len() < 8 {
        anyhow::bail!("备份文件过短");
    }
    let np = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let nm = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
    let psz = std::mem::size_of::<DISPLAYCONFIG_PATH_INFO>();
    let msz = std::mem::size_of::<DISPLAYCONFIG_MODE_INFO>();
    let need = 8 + np * psz + nm * msz;
    if buf.len() < need {
        anyhow::bail!("备份文件长度不符: have {} need {need}", buf.len());
    }
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = vec![unsafe { std::mem::zeroed() }; np];
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = vec![unsafe { std::mem::zeroed() }; nm];
    unsafe {
        std::ptr::copy_nonoverlapping(buf[8..].as_ptr(), paths.as_mut_ptr() as *mut u8, np * psz);
        std::ptr::copy_nonoverlapping(buf[8 + np * psz..].as_ptr(), modes.as_mut_ptr() as *mut u8, nm * msz);
    }
    Ok(RawTopology { paths, modes })
}

/// 诊断探针：对当前拓扑（安全 no-op）试多种 flag/数组组合，返回 (名称, rc)。
pub fn probe() -> Result<Vec<(String, i32)>> {
    let full = query_all()?;
    let active = query_active()?;
    let mut out = Vec::new();
    fn try_cfg(
        name: &str,
        paths: Option<&[DISPLAYCONFIG_PATH_INFO]>,
        modes: Option<&[DISPLAYCONFIG_MODE_INFO]>,
        flags: SET_DISPLAY_CONFIG_FLAGS,
        out: &mut Vec<(String, i32)>,
    ) {
        let rc = unsafe { SetDisplayConfig(paths, modes, flags) };
        out.push((name.to_string(), rc));
    }
    // canned 拓扑必须传 NULL 数组
    try_cfg("EXTEND(None,None)", None, None, SDC_TOPOLOGY_EXTEND, &mut out);
    try_cfg("EXTEND|ALLOW_CHANGES(None,None)", None, None, SDC_TOPOLOGY_EXTEND | SDC_ALLOW_CHANGES, &mut out);
    try_cfg("USE_DATABASE_CURRENT(None,None)", None, None, SDC_USE_DATABASE_CURRENT, &mut out);
    try_cfg("EXTEND|APPLY(None,None)", None, None, SDC_TOPOLOGY_EXTEND | SDC_APPLY, &mut out);
    // supplied 拓扑：路径数组 + None 模式
    try_cfg("TOPOLOGY_SUPPLIED|ALLOW_CHANGES(active,None)", Some(&active.paths), None, SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES, &mut out);
    try_cfg("TOPOLOGY_SUPPLIED|ALLOW_CHANGES(full,None)", Some(&full.paths), None, SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES, &mut out);
    // 显式供路径+模式
    try_cfg("USE_SUPPLIED|APPLY(active,Some)", Some(&active.paths), Some(&active.modes), SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY, &mut out);
    try_cfg("USE_SUPPLIED|APPLY|PERSIST(active,Some)", Some(&active.paths), Some(&active.modes), SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_PATH_PERSIST_IF_REQUIRED, &mut out);
    // 非管理员候选路径：TOPOLOGY_SUPPLIED + modeInfoIdx 置无效 + None 模式（瞬态，不持久化）
    let mut full_inv = query_all()?;
    for p in full_inv.paths.iter_mut() {
        p.sourceInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
        p.targetInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
    }
    try_cfg("TOPOLOGY_SUPPLIED|ALLOW_CHANGES(full_inv,None)", Some(&full_inv.paths), None, SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES, &mut out);
    let mut act_inv = query_active()?;
    for p in act_inv.paths.iter_mut() {
        p.sourceInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
        p.targetInfo.Anonymous.modeInfoIdx = 0xFFFFFFFF;
    }
    try_cfg("TOPOLOGY_SUPPLIED|ALLOW_CHANGES(active_inv,None)", Some(&act_inv.paths), None, SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES, &mut out);
    // 修正：必须含 SDC_APPLY 或 SDC_VALIDATE。TOPOLOGY_SUPPLIED 只读数据库 → 非管理员候选
    try_cfg("APPLY|TOPOLOGY_SUPPLIED|ALLOW_PATH_ORDER(full_inv,None)", Some(&full_inv.paths), None, SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES, &mut out);
    try_cfg("APPLY|TOPOLOGY_SUPPLIED|ALLOW_CHANGES|ALLOW_PATH_ORDER(full_inv,None)", Some(&full_inv.paths), None, SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_CHANGES | SDC_ALLOW_PATH_ORDER_CHANGES, &mut out);
    try_cfg("VALIDATE|TOPOLOGY_SUPPLIED|ALLOW_PATH_ORDER(full_inv,None)", Some(&full_inv.paths), None, SDC_VALIDATE | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES, &mut out);
    try_cfg("APPLY|TOPOLOGY_SUPPLIED|ALLOW_PATH_ORDER(active_inv,None)", Some(&act_inv.paths), None, SDC_APPLY | SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES, &mut out);
    Ok(out)
}

/// M0-5 监视器：每秒轮询活动拓扑，变化时打印活动屏的设备路径。
/// 用于验证插拔/睡眠重枚举后设备路径身份是否稳定（尤其 DisplayLink）。
/// 最终程序用 WM_DISPLAYCHANGE/WM_DEVICECHANGE 事件驱动 + 轮询兜底；spike 先用轮询证明概念。
pub fn watch(secs: u64) -> Result<()> {
    let start = std::time::Instant::now();
    let mut prev: Vec<String> = Vec::new();
    println!("watch 开始，持续 {secs}s。期间可插拔显示器或睡眠/唤醒机器，观察设备路径是否稳定。");
    loop {
        match query_active() {
            Ok(t) => {
                let mut sig: Vec<String> = t
                    .paths
                    .iter()
                    .filter(|p| (p.flags & 1) != 0)
                    .map(|p| target_device_path(p.targetInfo.adapterId, p.targetInfo.id))
                    .collect();
                sig.sort();
                if sig != prev {
                    println!("[{:.1}s] 拓扑变化: {} 块活动屏", start.elapsed().as_secs_f64(), sig.len());
                    for s in &sig {
                        println!("    {s}");
                    }
                    prev = sig;
                }
            }
            Err(e) => println!("[{:.1}s] 查询失败: {e:#}", start.elapsed().as_secs_f64()),
        }
        if start.elapsed().as_secs() >= secs {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    println!("watch 结束。");
    Ok(())
}
