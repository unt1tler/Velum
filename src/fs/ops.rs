use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::{HWND, MAX_PATH, POINT};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_SFUIObject, CMINVOKECOMMANDINFOEX, CMF_NORMAL,
    FOLDERID_RecycleBinFolder, FileOperation, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR,
    FOF_RENAMEONCOLLISION, FOFX_RECYCLEONDELETE, IContextMenu, IEnumShellItems, IFileOperation,
    IShellFolder, IShellItem, IShellItemArray, KF_FLAG_DEFAULT, SHBindToParent,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHEmptyRecycleBinW,
    SHGetKnownFolderItem, SHParseDisplayName, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
    SIGDN_FILESYSPATH, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};
use windows::core::{PCSTR, PCWSTR, s, w};

use crate::platform::to_wide_null;

use super::hash::inspect_zip;

#[derive(Clone, Debug)]
pub enum UndoAction {
    Rename { from: PathBuf, to: PathBuf },
    BatchRename { pairs: Vec<(PathBuf, PathBuf)> },
    Create { path: PathBuf },
    Move { items: Vec<(PathBuf, PathBuf)> },
}

fn ensure_sta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn create_shell_item(path: &Path) -> Result<IShellItem, windows::core::Error> {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
}

fn create_shell_item_array(paths: &[PathBuf]) -> Result<IShellItemArray, windows::core::Error> {
    unsafe {
        let mut pidls: Vec<*mut ITEMIDLIST> = Vec::with_capacity(paths.len());
        for p in paths {
            let wide = to_wide_null(&p.to_string_lossy());
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).is_ok()
                && !pidl.is_null()
            {
                pidls.push(pidl);
            }
        }
        let const_pidls: Vec<*const ITEMIDLIST> = pidls.iter().map(|&p| p as *const ITEMIDLIST).collect();
        let res = SHCreateShellItemArrayFromIDLists(&const_pidls);
        for p in pidls {
            CoTaskMemFree(Some(p as *const _));
        }
        res
    }
}

fn new_file_op(flags: u32) -> Result<IFileOperation, windows::core::Error> {
    ensure_sta();
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(windows::Win32::UI::Shell::FILEOPERATION_FLAGS(flags))?;
        Ok(op)
    }
}

pub fn copy_items(sources: &[PathBuf], dest_dir: &Path) -> Result<(), String> {
    if sources.is_empty() {
        return Ok(());
    }
    let res = (|| -> Result<(), windows::core::Error> {
        let op = new_file_op((FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR | FOF_RENAMEONCOLLISION).0)?;
        let arr = create_shell_item_array(sources)?;
        let dst = create_shell_item(dest_dir)?;
        unsafe {
            op.CopyItems(&arr, &dst)?;
            op.PerformOperations()?;
        }
        Ok(())
    })();
    res.map_err(|e| e.message())
}

pub fn move_items(sources: &[PathBuf], dest_dir: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let moved_pairs: Vec<(PathBuf, PathBuf)> = sources
        .iter()
        .filter_map(|s| {
            let name = s.file_name()?;
            Some((s.clone(), dest_dir.join(name)))
        })
        .collect();

    let res = (|| -> Result<(), windows::core::Error> {
        let op = new_file_op((FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR).0)?;
        let arr = create_shell_item_array(sources)?;
        let dst = create_shell_item(dest_dir)?;
        unsafe {
            op.MoveItems(&arr, &dst)?;
            op.PerformOperations()?;
        }
        Ok(())
    })();
    res.map(|()| moved_pairs).map_err(|e| e.message())
}

pub fn rename_item(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() || trimmed.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("Invalid file name".into());
    }
    let Some(parent) = path.parent() else {
        return Err("Cannot rename root path".into());
    };
    let target = parent.join(trimmed);
    let res = (|| -> Result<(), windows::core::Error> {
        let op = new_file_op(FOF_ALLOWUNDO.0)?;
        let item = create_shell_item(path)?;
        let new_w = to_wide_null(trimmed);
        unsafe {
            op.RenameItem(&item, PCWSTR(new_w.as_ptr()), None)?;
            op.PerformOperations()?;
        }
        Ok(())
    })();
    res.map(|()| target).map_err(|e| e.message())
}

pub fn rename_batch(pairs: &[(PathBuf, String)]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    use std::collections::HashSet;

    let mut active = Vec::new();
    let mut source_set: HashSet<String> = HashSet::new();
    for (src, new_name) in pairs {
        let trimmed = new_name.trim();
        if trimmed.is_empty() || trimmed.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            return Err(format!("Invalid file name: {trimmed}"));
        }
        let Some(parent) = src.parent() else {
            return Err("Cannot rename root path".into());
        };
        let dst = parent.join(trimmed);
        if dst != *src {
            source_set.insert(src.to_string_lossy().to_ascii_lowercase());
            active.push((src.clone(), dst));
        }
    }
    if active.is_empty() {
        return Ok(Vec::new());
    }

    let mut seen_dst: HashSet<String> = HashSet::new();
    for (_, dst) in &active {
        let key = dst.to_string_lossy().to_ascii_lowercase();
        if !seen_dst.insert(key.clone()) {
            return Err(format!(
                "Duplicate target name: {}",
                dst.file_name().and_then(|s| s.to_str()).unwrap_or("")
            ));
        }
        if dst.exists() && !source_set.contains(&key) {
            return Err(format!(
                "Already exists: {}",
                dst.file_name().and_then(|s| s.to_str()).unwrap_or("")
            ));
        }
    }

    let pid = std::process::id();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(active.len());
    for (i, (src, dst)) in active.iter().enumerate() {
        let parent = src.parent().unwrap();
        let mut tmp = parent.join(format!(".__velum_br_{pid}_{i}"));
        let mut extra = 0usize;
        while tmp.exists() {
            extra += 1;
            tmp = parent.join(format!(".__velum_br_{pid}_{i}_{extra}"));
        }
        if let Err(e) = std::fs::rename(src, &tmp) {
            for (orig, t, _) in staged.into_iter().rev() {
                let _ = std::fs::rename(&t, &orig);
            }
            return Err(format!("Rename failed: {e}"));
        }
        staged.push((src.clone(), tmp, dst.clone()));
    }

    let mut done: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(staged.len());
    for idx in 0..staged.len() {
        let (ref orig, ref tmp, ref dst) = staged[idx];
        if let Err(e) = std::fs::rename(tmp, dst) {
            for (o, f) in done.into_iter().rev() {
                let _ = std::fs::rename(&f, &o);
            }
            for (o, t, _) in staged[idx..].iter().rev() {
                let _ = std::fs::rename(t, o);
            }
            return Err(format!("Rename failed: {e}"));
        }
        done.push((orig.clone(), dst.clone()));
    }
    Ok(done)
}

pub fn delete_items(paths: &[PathBuf], permanent: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let res = (|| -> Result<(), windows::core::Error> {
        let flags = if permanent {
            FOF_NOCONFIRMMKDIR.0
        } else {
            FOF_ALLOWUNDO.0 | FOFX_RECYCLEONDELETE.0
        };
        let op = new_file_op(flags)?;
        let arr = create_shell_item_array(paths)?;
        unsafe {
            op.DeleteItems(&arr)?;
            op.PerformOperations()?;
        }
        Ok(())
    })();
    res.map_err(|e| e.message())
}

pub fn unique_path_in_dir(dir: &Path, base: &str, ext: Option<&str>) -> PathBuf {
    let make_name = |idx: usize| -> String {
        match (idx, ext) {
            (0, Some(e)) => format!("{base}.{e}"),
            (0, None) => base.to_string(),
            (n, Some(e)) => format!("{base} ({n}).{e}"),
            (n, None) => format!("{base} ({n})"),
        }
    };
    for i in 0..500 {
        let cand = dir.join(make_name(i));
        if !cand.exists() {
            return cand;
        }
    }
    match ext {
        Some(e) => dir.join(format!("{base}_new.{e}")),
        None => dir.join(format!("{base}_new")),
    }
}

pub fn create_folder(dir: &Path, base: &str) -> Result<PathBuf, String> {
    let path = unique_path_in_dir(dir, base, None);
    std::fs::create_dir(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn create_empty_file(dir: &Path, base: &str, ext: &str, initial: &str) -> Result<PathBuf, String> {
    let path = unique_path_in_dir(dir, base, Some(ext));
    std::fs::write(&path, initial.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn open_item(path: &Path) -> Result<(), String> {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| e.message())
    }
}

pub fn open_with_dialog(path: &Path) {
    let arg = format!("shell32.dll,OpenAs_RunDLL \"{}\"", path.to_string_lossy());
    let _ = Command::new("rundll32.exe").arg(arg).spawn();
}

pub fn open_properties(path: &Path) {
    let wide = to_wide_null(&path.to_string_lossy());
    let verb = to_wide_null("properties");
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let _ = ShellExecuteExW(&mut sei);
    }
}

pub fn empty_recycle_bin(hwnd: HWND) -> Result<(), String> {
    ensure_sta();
    unsafe { SHEmptyRecycleBinW(Some(hwnd), PCWSTR::null(), 0).map_err(|e| e.message()) }
}

pub fn invoke_recycle_verb(hwnd: HWND, disk_paths: &[PathBuf], verb: PCSTR) -> Result<usize, String> {
    if disk_paths.is_empty() {
        return Ok(0);
    }
    ensure_sta();
    unsafe {
        let rb_item: IShellItem = SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.message())?;
        let enum_items: IEnumShellItems = rb_item
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.message())?;
        let targets: std::collections::HashSet<String> = disk_paths
            .iter()
            .map(|p| p.to_string_lossy().to_ascii_lowercase())
            .collect();

        let mut matched_items: Vec<IShellItem> = Vec::new();
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            if let Some(item) = batch[0].take() {
                if let Ok(pw) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                    if let Ok(s) = pw.to_string() {
                        if targets.contains(&s.to_ascii_lowercase()) {
                            matched_items.push(item);
                        }
                    }
                    windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const _));
                }
            }
        }
        let count = matched_items.len();
        for item in matched_items {
            if let Ok(ctx) = item.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject) {
                let mut ici = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    hwnd,
                    lpVerb: verb,
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                ctx.InvokeCommand(&mut ici as *mut _ as *mut _)
                    .map_err(|e| e.message())?;
            }
        }
        Ok(count)
    }
}

pub fn restore_recycle_items(hwnd: HWND, disk_paths: &[PathBuf]) -> Result<usize, String> {
    invoke_recycle_verb(hwnd, disk_paths, s!("undelete"))
}

pub fn delete_recycle_items(hwnd: HWND, disk_paths: &[PathBuf]) -> Result<usize, String> {
    invoke_recycle_verb(hwnd, disk_paths, s!("delete"))
}

pub fn open_terminal_at(dir: &Path) {
    let wt = Command::new("wt.exe").arg("-d").arg(dir).spawn();
    if wt.is_err() {
        let _ = Command::new("powershell.exe")
            .arg("-NoExit")
            .arg("-Command")
            .arg(format!("Set-Location -LiteralPath '{}'", dir.to_string_lossy().replace('\'', "''")))
            .spawn();
    }
}

pub fn reveal_in_explorer(path: &Path) {
    let _ = Command::new("explorer.exe")
        .arg(format!("/select,{}", path.to_string_lossy()))
        .spawn();
}

pub fn smart_extract(archive: &Path) -> Result<PathBuf, String> {
    let parent = archive
        .parent()
        .ok_or_else(|| "Archive has no parent directory".to_string())?;
    let stem = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Extracted");

    let mut single_root: Option<String> = None;
    if let Some(entries) = inspect_zip(archive, 4096) {
        let mut roots = std::collections::HashSet::new();
        for e in &entries {
            let trimmed = e.name.trim_start_matches(['/', '\\']);
            if let Some(first) = trimmed.split(['/', '\\']).next() {
                if !first.is_empty() {
                    roots.insert(first.to_string());
                }
            }
            if roots.len() > 1 {
                break;
            }
        }
        if roots.len() == 1 {
            if let Some(only) = roots.into_iter().next() {
                if only != "."
                    && only != ".."
                    && !only.contains(':')
                    && entries.iter().all(|e| !e.name.split(['/', '\\']).any(|seg| seg == ".."))
                    && entries.iter().any(|e| e.name.contains('/') || e.name.contains('\\'))
                {
                    single_root = Some(only);
                }
            }
        }
    }

    let target_dir = if single_root.is_some() {
        parent.to_path_buf()
    } else {
        let folder = unique_path_in_dir(parent, stem, None);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        folder
    };

    let status = Command::new("tar.exe")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(&target_dir)
        .creation_flags_no_window()
        .output();

    match status {
        Ok(out) if out.status.success() => Ok(if let Some(r) = single_root {
            parent.join(r)
        } else {
            target_dir
        }),
        _ => {
            let ps = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &format!(
                        "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                        archive.to_string_lossy().replace('\'', "''"),
                        target_dir.to_string_lossy().replace('\'', "''")
                    ),
                ])
                .creation_flags_no_window()
                .output()
                .map_err(|e| e.to_string())?;
            if ps.status.success() {
                Ok(if let Some(r) = single_root {
                    parent.join(r)
                } else {
                    target_dir
                })
            } else {
                Err(String::from_utf8_lossy(&ps.stderr).trim().to_string())
            }
        }
    }
}

pub fn show_native_context_menu(hwnd: HWND, path: &Path, screen_pt: POINT) {
    ensure_sta();
    unsafe {
        let wide = to_wide_null(&path.to_string_lossy());
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None).is_err() || pidl.is_null() {
            return;
        }

        let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        let parent_folder: Result<IShellFolder, _> =
            SHBindToParent(pidl, Some(&mut child_pidl as *mut _ as *mut _));

        if let Ok(folder) = parent_folder {
            let child_const = [child_pidl as *const ITEMIDLIST];
            if let Ok(ctx_menu) = folder.GetUIObjectOf::<IContextMenu>(hwnd, &child_const, None) {
                if let Ok(hmenu) = CreatePopupMenu() {
                    if ctx_menu.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL).is_ok() {
                        let cmd = TrackPopupMenuEx(
                            hmenu,
                            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                            screen_pt.x,
                            screen_pt.y,
                            hwnd,
                            None,
                        );
                        if cmd.0 > 0 {
                            let id = (cmd.0 - 1) as usize;
                            let mut ici = CMINVOKECOMMANDINFOEX {
                                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                                hwnd,
                                lpVerb: PCSTR(id as *const u8),
                                lpVerbW: PCWSTR(id as *const u16),
                                nShow: SW_SHOWNORMAL.0,
                                ptInvoke: screen_pt,
                                ..Default::default()
                            };
                            let _ = ctx_menu.InvokeCommand(&mut ici as *mut _ as *mut _);
                        }
                    }
                    let _ = DestroyMenu(hmenu);
                }
            }
        }
        CoTaskMemFree(Some(pidl as *const _));
    }
}

pub trait CommandNoWindow {
    fn creation_flags_no_window(&mut self) -> &mut Self;
}

impl CommandNoWindow for Command {
    fn creation_flags_no_window(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        self.creation_flags(CREATE_NO_WINDOW)
    }
}

pub fn open_url(url: &str) {
    let w = to_wide_null(url);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpVerb: w!("open"),
            lpFile: PCWSTR(w.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let _ = ShellExecuteExW(&mut sei);
    }
}

pub fn compress_to_zip(sources: &[PathBuf], dest_zip: &Path) -> Result<(), String> {
    if sources.is_empty() {
        return Err("No items selected".into());
    }
    let quoted_list: Vec<String> = sources
        .iter()
        .map(|p| format!("'{}'", p.to_string_lossy().replace('\'', "''")))
        .collect();
    let dest_esc = dest_zip.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Compress-Archive -LiteralPath @({}) -DestinationPath '{}' -Force",
        quoted_list.join(","),
        dest_esc
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .creation_flags_no_window()
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn set_cloud_pin_state(paths: &[PathBuf], pin: bool) -> Result<(), String> {
    const ATTR_PINNED: u32 = 0x0008_0000;
    const ATTR_UNPINNED: u32 = 0x0010_0000;

    if paths.is_empty() {
        return Ok(());
    }
    let mut updated = 0usize;
    let mut last_err = String::new();
    for path in paths {
        let wide = to_wide_null(&path.to_string_lossy());
        unsafe {
            let cur = GetFileAttributesW(PCWSTR(wide.as_ptr()));
            if cur == INVALID_FILE_ATTRIBUTES {
                last_err = format!("Could not read attributes for {}", path.display());
                continue;
            }
            let next = if pin {
                (cur | ATTR_PINNED) & !ATTR_UNPINNED
            } else {
                (cur | ATTR_UNPINNED) & !ATTR_PINNED
            };
            if SetFileAttributesW(PCWSTR(wide.as_ptr()), windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(next)).is_ok() {
                updated += 1;
            } else {
                last_err = "Cloud sync provider did not accept this attribute change".to_string();
            }
        }
    }
    if updated > 0 {
        Ok(())
    } else if !last_err.is_empty() {
        Err(last_err)
    } else {
        Err("No items updated".to_string())
    }
}

pub fn hydrate_cloud_file(path: &Path) -> Result<(), String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("Failed to download: {e}"))?;
    let mut buf = [0u8; 4096];
    let _ = f.read(&mut buf).map_err(|e| format!("Failed to download: {e}"))?;
    Ok(())
}

#[allow(dead_code)]
fn _max_path_guard() -> usize {
    MAX_PATH as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_batch_handles_cycles_and_conflicts() {
        let dir = std::env::temp_dir().join(format!("velum_br_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("01.txt");
        let b = dir.join("02.txt");
        let c = dir.join("existing.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        std::fs::write(&c, b"c").unwrap();

        let done = rename_batch(&[(a.clone(), "02.txt".into()), (b.clone(), "01.txt".into())]).unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read(&a).unwrap(), b"b");
        assert_eq!(std::fs::read(&b).unwrap(), b"a");

        let err = rename_batch(&[(a.clone(), "existing.txt".into())]);
        assert!(err.is_err());
        assert_eq!(std::fs::read(&a).unwrap(), b"b");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
