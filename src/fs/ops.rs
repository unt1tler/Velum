use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, FreeLibrary, GENERIC_READ, GENERIC_WRITE,
    HLOCAL, HWND, LocalFree, MAX_PATH, POINT, PROPERTYKEY,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
    AclSizeInformation, DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, INHERITED_ACE,
    LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetFileAttributesW,
    GetLogicalDriveStringsW, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING, SetFileAttributesW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IDataObject, IPersistFile, STGM_READ,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_EnumItems, BHID_SFUIObject, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFOEX,
    CMF_NORMAL, FOLDERID_RecycleBinFolder, FileOpenDialog, FileOperation, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION,
    FOFX_RECYCLEONDELETE, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, IContextMenu,
    IEnumShellItems, IFileOpenDialog, IFileOperation, IShellFolder, IShellItem, IShellItem2,
    IShellItemArray, IShellLinkW, KF_FLAG_DEFAULT, SHBindToParent, SHCNE_ASSOCCHANGED,
    SHCNF_IDLIST, SHChangeNotify, SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists,
    SHEmptyRecycleBinW, SHGetKnownFolderItem, SHMultiFileProperties, SHParseDisplayName,
    SHQUERYRBINFO, SHQueryRecycleBinW, SEE_MASK_INVOKEIDLIST, SEE_MASK_UNICODE, SHELLEXECUTEINFOW,
    SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEEDITING, SLGP_RAWPATH,
    ShellExecuteExW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SW_SHOWNORMAL, SystemParametersInfoW, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};
use windows::core::{GUID, Interface, PCSTR, PCWSTR, PWSTR, s, w};

use crate::platform::to_wide_null;

#[derive(Clone, Debug)]
pub enum UndoAction {
    Rename { from: PathBuf, to: PathBuf },
    BatchRename { pairs: Vec<(PathBuf, PathBuf)> },
    Create { path: PathBuf },
    Move { items: Vec<(PathBuf, PathBuf)> },
    CopyCreated { paths: Vec<PathBuf> },
    Recycle { original_paths: Vec<PathBuf> },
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
            if let Err(err) = SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) {
                for prev in pidls {
                    CoTaskMemFree(Some(prev as *const _));
                }
                return Err(err);
            }
            if pidl.is_null() {
                for prev in pidls {
                    CoTaskMemFree(Some(prev as *const _));
                }
                return Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL));
            }
            pidls.push(pidl);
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
    let _com = super::init_sta();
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
    let _com = super::init_sta();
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
    res.map(|()| {
        moved_pairs
            .into_iter()
            .filter(|(src, dst)| !src.exists() && dst.exists())
            .collect()
    })
    .map_err(|e| e.message())
}

pub fn is_valid_windows_filename(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.ends_with(['.', ' '])
        || trimmed.chars().any(|c| (c as u32) < 0x20 || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return false;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub fn encode_powershell_command(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for u in script.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        out.push(if chunk.len() > 1 { TABLE[((b1 & 0x0F) << 2) | (b2 >> 6)] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[b2 & 0x3F] as char } else { '=' });
    }
    out
}

pub fn rename_item(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if !is_valid_windows_filename(trimmed) {
        return Err("Invalid file name".into());
    }
    let Some(parent) = path.parent() else {
        return Err("Cannot rename root path".into());
    };
    let target = parent.join(trimmed);
    let _com = super::init_sta();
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
        if !is_valid_windows_filename(trimmed) {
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
        if dst.symlink_metadata().is_ok() && !source_set.contains(&key) {
            return Err(format!(
                "Already exists: {}",
                dst.file_name().and_then(|s| s.to_str()).unwrap_or("")
            ));
        }
    }

    let pid = std::process::id();
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::with_capacity(active.len());
    for (i, (src, dst)) in active.iter().enumerate() {
        let Some(parent) = src.parent() else {
            for (orig, t, _) in staged.into_iter().rev() {
                let _ = std::fs::rename(&t, &orig);
            }
            return Err("Cannot rename root path".into());
        };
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
    let _com = super::init_sta();
    let res = (|| -> Result<(), windows::core::Error> {
        let flags = if permanent {
            FOF_NOCONFIRMATION.0 | FOF_NOCONFIRMMKDIR.0 | FOF_NOERRORUI.0
        } else {
            FOF_ALLOWUNDO.0 | FOFX_RECYCLEONDELETE.0 | FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0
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
    for i in 0..500 {
        let name = if i == 0 { base.to_string() } else { format!("{base} ({i})") };
        let cand = dir.join(name);
        match std::fs::create_dir(&cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Could not pick unique folder name".into())
}

pub fn create_empty_file(dir: &Path, base: &str, ext: &str, initial: &str) -> Result<PathBuf, String> {
    use std::io::Write as _;
    for i in 0..500 {
        let name = if i == 0 {
            format!("{base}.{ext}")
        } else {
            format!("{base} ({i}).{ext}")
        };
        let cand = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(mut f) => {
                f.write_all(initial.as_bytes()).map_err(|e| e.to_string())?;
                return Ok(cand);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Could not pick unique file name".into())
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

pub(crate) fn format_tool_spawn_error(tool: &str, hint: &str, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        if hint.is_empty() {
            format!("{tool} was not found on this PC.")
        } else {
            format!("{tool} was not found. {hint}")
        }
    } else {
        format!("Failed to launch {tool}: {err}")
    }
}

pub fn open_in_editor(path: &Path, editor: crate::theme::TextEditorApp) -> Result<(), String> {
    use crate::theme::TextEditorApp;
    match editor {
        TextEditorApp::SystemDefault => open_item(path),
        TextEditorApp::Notepad => Command::new("notepad.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                format_tool_spawn_error(
                    "Notepad (notepad.exe)",
                    "Ensure Windows Notepad is installed or choose another editor in Settings.",
                    &e,
                )
            }),
        TextEditorApp::VsCode => {
            if Command::new("code.cmd").arg(path).spawn().is_ok()
                || Command::new("code").arg(path).spawn().is_ok()
            {
                return Ok(());
            }
            let candidates = [
                std::env::var_os("LOCALAPPDATA")
                    .map(|p| PathBuf::from(p).join(r"Programs\Microsoft VS Code\Code.exe")),
                std::env::var_os("ProgramFiles")
                    .map(|p| PathBuf::from(p).join(r"Microsoft VS Code\Code.exe")),
            ];
            for c in candidates.into_iter().flatten() {
                if c.is_file() {
                    return Command::new(c)
                        .arg(path)
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| format!("Failed to launch VS Code: {e}"));
                }
            }
            Err("VS Code was not found on this PC".into())
        }
        TextEditorApp::NotepadPlusPlus => {
            let candidates = [
                std::env::var_os("ProgramFiles")
                    .map(|p| PathBuf::from(p).join(r"Notepad++\notepad++.exe")),
                std::env::var_os("ProgramFiles(x86)")
                    .map(|p| PathBuf::from(p).join(r"Notepad++\notepad++.exe")),
            ];
            for c in candidates.into_iter().flatten() {
                if c.is_file() {
                    return Command::new(c)
                        .arg(path)
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| format!("Failed to launch Notepad++: {e}"));
                }
            }
            Command::new("notepad++.exe")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| {
                    format_tool_spawn_error(
                        "Notepad++",
                        "Install Notepad++ or choose another editor in Settings.",
                        &e,
                    )
                })
        }
    }
}

pub fn open_with_dialog(path: &Path) {
    let _ = Command::new("rundll32.exe")
        .arg("shell32.dll,OpenAs_RunDLL")
        .arg(path)
        .spawn();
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

pub fn open_multi_properties(hwnd: HWND, paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    if paths.len() == 1 {
        let wide = to_wide_null(&paths[0].to_string_lossy());
        let verb = to_wide_null("properties");
        unsafe {
            let mut sei = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_INVOKEIDLIST,
                hwnd,
                lpVerb: PCWSTR(verb.as_ptr()),
                lpFile: PCWSTR(wide.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            return ShellExecuteExW(&mut sei).map_err(|e| e.message());
        }
    }

    let _com = super::init_sta();
    let res = (|| -> Result<(), windows::core::Error> {
        let arr = create_shell_item_array(paths)?;
        let data_obj: IDataObject = unsafe { arr.BindToHandler(None, &BHID_DataObject)? };
        unsafe { SHMultiFileProperties(&data_obj, 0) }
    })();
    if let Err(err) = res {
        if let Some(first) = paths.first() {
            open_properties(first);
            return Ok(());
        }
        return Err(err.message());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct RecycleBinStats {
    pub total_items: i64,
    pub total_bytes: i64,
    pub drives: Vec<(String, i64, i64)>,
}

pub fn query_recycle_bin_stats() -> RecycleBinStats {
    let mut overall = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    let (total_items, total_bytes) = unsafe {
        if SHQueryRecycleBinW(PCWSTR::null(), &mut overall).is_ok() {
            (overall.i64NumItems, overall.i64Size)
        } else {
            (0, 0)
        }
    };

    let mut drives = Vec::new();
    unsafe {
        let mut buf = [0u16; 512];
        let len = GetLogicalDriveStringsW(Some(&mut buf));
        let max = (len as usize).min(buf.len());
        let mut idx = 0usize;
        while idx < max && buf[idx] != 0 {
            let end = buf[idx..max].iter().position(|&c| c == 0).unwrap_or(0);
            if end == 0 {
                break;
            }
            let root_str = String::from_utf16_lossy(&buf[idx..idx + end]);
            let root_w = to_wide_null(&root_str);
            let dtype = GetDriveTypeW(PCWSTR(root_w.as_ptr()));
            if dtype == 3 {
                let mut drv_info = SHQUERYRBINFO {
                    cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
                    ..Default::default()
                };
                if SHQueryRecycleBinW(PCWSTR(root_w.as_ptr()), &mut drv_info).is_ok() {
                    drives.push((
                        root_str.trim_end_matches('\\').to_string(),
                        drv_info.i64NumItems,
                        drv_info.i64Size,
                    ));
                }
            }
            idx += end + 1;
        }
    }

    RecycleBinStats {
        total_items,
        total_bytes,
        drives,
    }
}

pub fn open_recycle_bin_properties(hwnd: HWND) -> Result<(), String> {
    let _com = super::init_sta();
    unsafe {
        if let Ok(rb_item) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
        {
            if let Ok(ctx) = rb_item.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject) {
                let mut ici = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    hwnd,
                    lpVerb: s!("properties"),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                if ctx.InvokeCommand(&mut ici as *mut _ as *mut _).is_ok() {
                    return Ok(());
                }
            }
        }
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            hwnd,
            lpVerb: w!("properties"),
            lpFile: w!("shell:RecycleBinFolder"),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| e.message())
    }
}

pub fn empty_recycle_bin(hwnd: HWND) -> Result<(), String> {
    let _com = super::init_sta();
    const SHERB_NOCONFIRMATION: u32 = 0x0000_0001;
    unsafe {
        SHEmptyRecycleBinW(Some(hwnd), PCWSTR::null(), SHERB_NOCONFIRMATION)
            .map_err(|e| e.message())
    }
}

unsafe fn collect_recycle_items(disk_paths: &[PathBuf]) -> Result<Vec<IShellItem>, String> {
    unsafe {
        let rb_item: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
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
        Ok(matched_items)
    }
}

pub fn invoke_recycle_verb(hwnd: HWND, disk_paths: &[PathBuf], verb: PCSTR) -> Result<usize, String> {
    if disk_paths.is_empty() {
        return Ok(0);
    }
    let _com = super::init_sta();
    unsafe {
        let matched_items = collect_recycle_items(disk_paths)?;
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

const PKEY_ORIG_LOCATION: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 2,
};

fn normalize_cmp_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn recycle_path_matches_item(
    target_norm: &str,
    disk_norm: &str,
    orig_dir: &str,
    display_name: &str,
    editing_name: &str,
) -> bool {
    if !disk_norm.is_empty() && target_norm == disk_norm {
        return true;
    }
    if orig_dir.is_empty() {
        return (!display_name.is_empty() && target_norm == normalize_cmp_path(Path::new(display_name)))
            || (!editing_name.is_empty() && target_norm == normalize_cmp_path(Path::new(editing_name)));
    }
    if !display_name.is_empty()
        && target_norm == normalize_cmp_path(&Path::new(orig_dir).join(display_name))
    {
        return true;
    }
    if !editing_name.is_empty()
        && target_norm == normalize_cmp_path(&Path::new(orig_dir).join(editing_name))
    {
        return true;
    }
    display_name.is_empty()
        && editing_name.is_empty()
        && target_norm == normalize_cmp_path(Path::new(orig_dir))
}

unsafe fn shell_item_display_name(item: &IShellItem, sigdn: windows::Win32::UI::Shell::SIGDN) -> String {
    unsafe {
        item.GetDisplayName(sigdn)
            .ok()
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0 as *const _));
                s
            })
            .unwrap_or_default()
    }
}

unsafe fn invoke_recycle_undelete(items: &[IShellItem]) -> Result<usize, String> {
    let mut restored = 0usize;
    unsafe {
        for item in items {
            let ctx: IContextMenu = item
                .BindToHandler(None, &BHID_SFUIObject)
                .map_err(|e| e.message())?;
            if let Ok(hmenu) = CreatePopupMenu() {
                let _ = ctx.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL);
                let mut ici = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: SEE_MASK_UNICODE,
                    lpVerb: s!("undelete"),
                    lpVerbW: w!("undelete"),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                let res = ctx.InvokeCommand(&mut ici as *mut _ as *mut _);
                let _ = DestroyMenu(hmenu);
                res.map_err(|e| e.message())?;
                restored += 1;
            } else {
                let mut ici = CMINVOKECOMMANDINFOEX {
                    cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                    fMask: SEE_MASK_UNICODE,
                    lpVerb: s!("undelete"),
                    lpVerbW: w!("undelete"),
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                ctx.InvokeCommand(&mut ici as *mut _ as *mut _)
                    .map_err(|e| e.message())?;
                restored += 1;
            }
        }
    }
    Ok(restored)
}

pub fn restore_recycled_paths(target_paths: &[PathBuf]) -> Result<usize, String> {
    if target_paths.is_empty() {
        return Ok(0);
    }
    let _com = super::init_sta();
    let mut remaining: Vec<String> = target_paths
        .iter()
        .map(|p| normalize_cmp_path(p))
        .collect();

    unsafe {
        let rb_item: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| e.message())?;
        let enum_items: IEnumShellItems = rb_item
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.message())?;

        let mut matched: Vec<IShellItem> = Vec::new();
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            let Some(item) = batch[0].take() else {
                continue;
            };
            let disk_path = shell_item_display_name(&item, SIGDN_FILESYSPATH);
            let disk_norm = normalize_cmp_path(Path::new(&disk_path));
            let display_name = shell_item_display_name(&item, SIGDN_NORMALDISPLAY);
            let editing_name = shell_item_display_name(&item, SIGDN_PARENTRELATIVEEDITING);
            let orig_dir = item
                .cast::<IShellItem2>()
                .ok()
                .and_then(|item2| {
                    item2.GetString(&PKEY_ORIG_LOCATION).ok().map(|pw| {
                        let s = pw.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(pw.0 as *const _));
                        s
                    })
                })
                .unwrap_or_default();

            if let Some(pos) = remaining.iter().position(|t| {
                recycle_path_matches_item(t, &disk_norm, &orig_dir, &display_name, &editing_name)
            }) {
                remaining.swap_remove(pos);
                matched.push(item);
                if remaining.is_empty() {
                    break;
                }
            }
        }

        if matched.is_empty() {
            return Err("Selected item was not found in Recycle Bin".to_string());
        }
        invoke_recycle_undelete(&matched)
    }
}

pub fn restore_all_recycle_items() -> Result<usize, String> {
    let _com = super::init_sta();
    unsafe {
        let rb_item: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| e.message())?;
        let enum_items: IEnumShellItems = rb_item
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.message())?;

        let mut items: Vec<IShellItem> = Vec::new();
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            if let Some(item) = batch[0].take() {
                items.push(item);
            }
        }

        if items.is_empty() {
            return Ok(0);
        }
        invoke_recycle_undelete(&items)
    }
}

pub fn delete_recycle_items(_hwnd: HWND, disk_paths: &[PathBuf]) -> Result<usize, String> {
    if disk_paths.is_empty() {
        return Ok(0);
    }
    let _com = super::init_sta();
    unsafe {
        let matched_items = collect_recycle_items(disk_paths)?;
        let count = matched_items.len();
        if count == 0 {
            return Ok(0);
        }
        let op = new_file_op(FOF_NOCONFIRMATION.0 | FOF_NOERRORUI.0).map_err(|e| e.message())?;
        for item in matched_items {
            op.DeleteItem(&item, None).map_err(|e| e.message())?;
        }
        op.PerformOperations().map_err(|e| e.message())?;
        Ok(count)
    }
}

pub fn open_terminal_at(dir: &Path) {
    let _ = open_terminal_at_with(dir, crate::theme::TerminalApp::Auto);
}

pub fn open_terminal_at_with(dir: &Path, terminal: crate::theme::TerminalApp) -> Result<(), String> {
    use crate::theme::TerminalApp;
    let target = if dir.is_file() {
        dir.parent().unwrap_or(dir)
    } else if dir.is_dir() {
        dir
    } else {
        Path::new("C:\\")
    };
    match terminal {
        TerminalApp::Auto => {
            if Command::new("wt.exe").arg("-d").arg(target).spawn().is_ok() {
                return Ok(());
            }
            if Command::new("powershell.exe")
                .arg("-NoExit")
                .current_dir(target)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
            if Command::new("pwsh.exe")
                .arg("-NoExit")
                .current_dir(target)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
            Command::new("cmd.exe")
                .arg("/K")
                .current_dir(target)
                .spawn()
                .map(|_| ())
                .map_err(|e| {
                    format_tool_spawn_error(
                        "A supported terminal (wt.exe / powershell.exe / cmd.exe)",
                        "Install Windows Terminal or PowerShell 7.",
                        &e,
                    )
                })
        }
        TerminalApp::WindowsTerminal => Command::new("wt.exe")
            .arg("-d")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                format_tool_spawn_error(
                    "Windows Terminal (wt.exe)",
                    "Install Windows Terminal from Microsoft Store or switch terminal in Settings.",
                    &e,
                )
            }),
        TerminalApp::PowerShell => {
            if Command::new("pwsh.exe")
                .arg("-NoExit")
                .current_dir(target)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
            Command::new("powershell.exe")
                .arg("-NoExit")
                .current_dir(target)
                .spawn()
                .map(|_| ())
                .map_err(|e| {
                    format_tool_spawn_error(
                        "PowerShell (pwsh.exe / powershell.exe)",
                        "Install PowerShell 7 or switch terminal in Settings.",
                        &e,
                    )
                })
        }
        TerminalApp::Cmd => Command::new("cmd.exe")
            .arg("/K")
            .current_dir(target)
            .spawn()
            .map(|_| ())
            .map_err(|e| {
                format_tool_spawn_error(
                    "Command Prompt (cmd.exe)",
                    "Ensure cmd.exe is available on PATH.",
                    &e,
                )
            }),
    }
}

pub fn reveal_in_explorer(path: &Path) {
    let _ = Command::new("explorer.exe")
        .arg(format!("/select,{}", path.to_string_lossy()))
        .spawn();
}

pub fn smart_extract(archive: &Path) -> Result<PathBuf, String> {
    super::archive::extract_all_smart(archive)
}

pub fn pick_folder_dialog(hwnd: HWND, initial_dir: Option<&Path>, title: &str) -> Option<PathBuf> {
    let _com = super::init_sta();
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        let opts = dialog.GetOptions().ok()?;
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR);
        let title_w = to_wide_null(title);
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
            let dir_w = to_wide_null(&dir.to_string_lossy());
            if let Ok(folder_item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None) {
                let _ = dialog.SetFolder(&folder_item);
            }
        }
        if dialog.Show(Some(hwnd)).is_err() {
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.as_ptr() as *const _));
        s.map(PathBuf::from)
    }
}

pub fn show_native_context_menu(hwnd: HWND, path: &Path, screen_pt: POINT) {
    let _com = super::init_sta();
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
                                fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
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
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return;
    }
    let w = to_wide_null(trimmed);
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
    let cancel = std::sync::atomic::AtomicBool::new(false);
    super::archive::compress_archive_with_progress(
        sources,
        dest_zip,
        &super::archive::ArchiveCompressOpts {
            format: super::archive::ArchiveFormat::Zip,
            store_only: false,
            password: None,
        },
        &cancel,
        &mut |_| {},
    )
}

#[derive(Clone, Debug)]
pub struct AclEntryInfo {
    pub principal: String,
    pub access_kind: String,
    pub rights: String,
    pub inherited: bool,
}

#[derive(Clone, Debug)]
pub struct NtfsPermissionsInfo {
    pub owner: String,
    pub entries: Vec<AclEntryInfo>,
}

struct SecurityDescriptorGuard(PSECURITY_DESCRIPTOR);

impl Drop for SecurityDescriptorGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
}

unsafe fn sid_to_display_name(
    sid: PSID,
    convert_sid_fn: Option<unsafe extern "system" fn(PSID, *mut PWSTR) -> i32>,
) -> String {
    if sid.0.is_null() {
        return "Unknown".to_string();
    }
    let mut name_len = 0u32;
    let mut dom_len = 0u32;
    let mut sid_use = SID_NAME_USE::default();
    unsafe {
        let _ = LookupAccountSidW(
            PCWSTR::null(),
            sid,
            None,
            &mut name_len,
            None,
            &mut dom_len,
            &mut sid_use,
        );
        if name_len > 0 {
            let mut name_buf = vec![0u16; name_len as usize];
            let mut dom_buf = vec![0u16; dom_len.max(1) as usize];
            if LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                Some(PWSTR(dom_buf.as_mut_ptr())),
                &mut dom_len,
                &mut sid_use,
            )
            .is_ok()
            {
                let name = String::from_utf16_lossy(&name_buf[..(name_len as usize).min(name_buf.len())]);
                let dom = String::from_utf16_lossy(&dom_buf[..(dom_len as usize).min(dom_buf.len())]);
                let name_clean = name.trim_end_matches('\0');
                let dom_clean = dom.trim_end_matches('\0');
                if !name_clean.is_empty() {
                    if dom_clean.is_empty() {
                        return name_clean.to_string();
                    }
                    return format!("{dom_clean}\\{name_clean}");
                }
            }
        }
        if let Some(conv) = convert_sid_fn {
            let mut str_sid = PWSTR::null();
            if conv(sid, &mut str_sid) != 0 && !str_sid.is_null() {
                let s = str_sid.to_string().unwrap_or_else(|_| "Unknown SID".to_string());
                let _ = LocalFree(Some(HLOCAL(str_sid.0 as *mut _)));
                return s;
            }
        }
    }
    "Unknown SID".to_string()
}

fn format_access_rights(mask: u32) -> String {
    const FILE_ALL_ACCESS_MASK: u32 = 0x001F_01FF;
    const FILE_MODIFY_MASK: u32 = 0x0013_01BF;
    const FILE_READ_EXEC_MASK: u32 = 0x0012_00A9;
    const FILE_READ_MASK: u32 = 0x0012_0089;
    const FILE_WRITE_MASK: u32 = 0x0010_0116;

    if (mask & FILE_ALL_ACCESS_MASK) == FILE_ALL_ACCESS_MASK || (mask & 0x1000_0000) != 0 {
        return "Full control".to_string();
    }
    if (mask & FILE_MODIFY_MASK) == FILE_MODIFY_MASK {
        return "Modify".to_string();
    }
    if (mask & FILE_READ_EXEC_MASK) == FILE_READ_EXEC_MASK {
        return "Read & execute".to_string();
    }
    if (mask & FILE_READ_MASK) == FILE_READ_MASK {
        return "Read".to_string();
    }
    if (mask & FILE_WRITE_MASK) == FILE_WRITE_MASK {
        return "Write".to_string();
    }

    let mut parts = Vec::new();
    if (mask & (0x0000_0001 | 0x8000_0000)) != 0 {
        parts.push("Read");
    }
    if (mask & (0x0000_0002 | 0x0000_0004 | 0x4000_0000)) != 0 {
        parts.push("Write");
    }
    if (mask & (0x0000_0020 | 0x2000_0000)) != 0 {
        parts.push("Execute");
    }
    if (mask & 0x0001_0000) != 0 {
        parts.push("Delete");
    }
    if (mask & 0x0004_0000) != 0 {
        parts.push("Change permissions");
    }
    if (mask & 0x0008_0000) != 0 {
        parts.push("Take ownership");
    }
    if parts.is_empty() {
        format!("Special (0x{mask:08X})")
    } else {
        parts.join(", ")
    }
}

pub fn read_ntfs_permissions(path: &Path) -> Result<NtfsPermissionsInfo, String> {
    type GetNamedSecurityInfoWFn = unsafe extern "system" fn(
        PCWSTR,
        u32,
        u32,
        *mut PSID,
        *mut PSID,
        *mut *mut ACL,
        *mut *mut ACL,
        *mut PSECURITY_DESCRIPTOR,
    ) -> u32;
    type ConvertSidToStringSidWFn = unsafe extern "system" fn(PSID, *mut PWSTR) -> i32;

    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let lib = LoadLibraryW(w!("advapi32.dll")).map_err(|e| e.message())?;
        let res = (|| -> Result<NtfsPermissionsInfo, String> {
            let get_info_proc = GetProcAddress(lib, s!("GetNamedSecurityInfoW"))
                .ok_or_else(|| "GetNamedSecurityInfoW unavailable".to_string())?;
            let get_named_security_info: GetNamedSecurityInfoWFn = std::mem::transmute(get_info_proc);
            let convert_sid_fn: Option<ConvertSidToStringSidWFn> =
                GetProcAddress(lib, s!("ConvertSidToStringSidW"))
                    .map(|p| std::mem::transmute(p));

            let mut owner_sid = PSID::default();
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR::default();

            const SE_FILE_OBJECT_VAL: u32 = 1;
            let sec_info = (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).0;
            let status = get_named_security_info(
                PCWSTR(wide.as_ptr()),
                SE_FILE_OBJECT_VAL,
                sec_info,
                &mut owner_sid,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            );
            let _sd_guard = SecurityDescriptorGuard(sd);
            if status != ERROR_SUCCESS.0 {
                return Err(format!("Failed to read security descriptor (error {status})"));
            }

            let owner = sid_to_display_name(owner_sid, convert_sid_fn);
            let mut entries = Vec::new();
            if !dacl.is_null() {
                let mut size_info = ACL_SIZE_INFORMATION::default();
                if GetAclInformation(
                    dacl,
                    &mut size_info as *mut _ as *mut _,
                    std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                    AclSizeInformation,
                )
                .is_ok()
                {
                    for idx in 0..size_info.AceCount {
                        let mut ace_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                        if GetAce(dacl, idx, &mut ace_ptr).is_err() || ace_ptr.is_null() {
                            continue;
                        }
                        let header = *(ace_ptr as *const ACE_HEADER);
                        let inherited = (header.AceFlags as u32 & INHERITED_ACE.0) != 0;
                        let (access_kind, mask, sid) = match header.AceType as u32 {
                            ACCESS_ALLOWED_ACE_TYPE => {
                                let ace = &*(ace_ptr as *const ACCESS_ALLOWED_ACE);
                                (
                                    "Allow".to_string(),
                                    ace.Mask,
                                    PSID(&ace.SidStart as *const u32 as *mut _),
                                )
                            }
                            ACCESS_DENIED_ACE_TYPE => {
                                let ace = &*(ace_ptr as *const ACCESS_DENIED_ACE);
                                (
                                    "Deny".to_string(),
                                    ace.Mask,
                                    PSID(&ace.SidStart as *const u32 as *mut _),
                                )
                            }
                            _ => continue,
                        };
                        let principal = sid_to_display_name(sid, convert_sid_fn);
                        let rights = format_access_rights(mask);
                        entries.push(AclEntryInfo {
                            principal,
                            access_kind,
                            rights,
                            inherited,
                        });
                    }
                }
            }

            Ok(NtfsPermissionsInfo { owner, entries })
        })();
        let _ = FreeLibrary(lib);
        res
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
    let mut f = std::fs::File::open(path).map_err(|e| format!("Failed to download: {e}"))?;
    let mut sink = std::io::sink();
    std::io::copy(&mut f, &mut sink).map_err(|e| format!("Failed to download: {e}"))?;
    Ok(())
}

pub fn is_system_drive(path: &Path) -> bool {
    let sys = std::env::var_os("SystemDrive")
        .map(|s| s.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase())
        .unwrap_or_else(|| "c:".to_string());
    let drv = path
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    drv == sys
}

pub fn is_usb_or_sd_fixed_drive(root_str: &str) -> bool {
    let letter = root_str.trim_end_matches(['\\', '/']);
    if letter.len() != 2 || !letter.ends_with(':') {
        return false;
    }
    let dev = format!("\\\\.\\{letter}");
    let wide = to_wide_null(&dev);
    unsafe {
        let Ok(handle) = CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        ) else {
            return false;
        };
        if handle.is_invalid() {
            return false;
        }
        #[repr(C)]
        struct StoragePropertyQuery {
            property_id: u32,
            query_type: u32,
            additional: [u8; 1],
        }
        let query = StoragePropertyQuery {
            property_id: 0,
            query_type: 0,
            additional: [0],
        };
        let mut out = [0u8; 256];
        let mut bytes_ret = 0u32;
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const _),
            std::mem::size_of::<StoragePropertyQuery>() as u32,
            Some(out.as_mut_ptr() as *mut _),
            out.len() as u32,
            Some(&mut bytes_ret),
            None,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && bytes_ret >= 32 {
            let bus_type = u32::from_le_bytes([out[28], out[29], out[30], out[31]]);
            let removable_media = out[10] != 0;
            return removable_media || matches!(bus_type, 7 | 12 | 13);
        }
    }
    false
}

pub fn eject_drive(path: &Path) -> Result<String, String> {
    let letter = path.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    if letter.len() != 2 || !letter.ends_with(':') {
        return Err("Not a valid drive root".to_string());
    }
    if is_system_drive(path) {
        return Err("Cannot eject system drive".to_string());
    }

    let _com = super::init_sta();
    let norm_root = format!("{letter}\\");
    let shell_ok = (|| -> Result<(), windows::core::Error> {
        let item = create_shell_item(Path::new(&norm_root))?;
        unsafe {
            let ctx: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject)?;
            let mut ici = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                lpVerb: s!("eject"),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            ctx.InvokeCommand(&mut ici as *mut _ as *mut _)
        }
    })();

    if shell_ok.is_ok() {
        std::thread::sleep(std::time::Duration::from_millis(160));
        if !Path::new(&norm_root).exists() {
            return Ok(format!("Safe to remove {letter}"));
        }
    }

    let dev = format!("\\\\.\\{letter}");
    let dev_w = to_wide_null(&dev);
    unsafe {
        let handle = match CreateFileW(
            PCWSTR(dev_w.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                if shell_ok.is_ok() {
                    return Ok(format!("Safe to remove {letter}"));
                }
                return Err(format!("Could not access {letter}: {}", e.message()));
            }
        };

        const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
        const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
        const IOCTL_STORAGE_MEDIA_REMOVAL: u32 = 0x002D_4804;
        const IOCTL_STORAGE_EJECT_MEDIA: u32 = 0x002D_4808;

        let mut bytes = 0u32;
        let mut locked = false;
        for _ in 0..4 {
            if DeviceIoControl(handle, FSCTL_LOCK_VOLUME, None, 0, None, 0, Some(&mut bytes), None).is_ok() {
                locked = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        if !locked {
            let _ = CloseHandle(handle);
            if shell_ok.is_ok() {
                return Ok(format!("Eject requested for {letter}"));
            }
            return Err(format!("{letter} is currently in use by another program"));
        }

        let _ = DeviceIoControl(handle, FSCTL_DISMOUNT_VOLUME, None, 0, None, 0, Some(&mut bytes), None);
        let prevent: [u8; 1] = [0];
        let _ = DeviceIoControl(
            handle,
            IOCTL_STORAGE_MEDIA_REMOVAL,
            Some(prevent.as_ptr() as *const _),
            1,
            None,
            0,
            Some(&mut bytes),
            None,
        );
        let ej_res = DeviceIoControl(handle, IOCTL_STORAGE_EJECT_MEDIA, None, 0, None, 0, Some(&mut bytes), None);
        let _ = CloseHandle(handle);

        match ej_res {
            Ok(()) => Ok(format!("Safe to remove {letter}")),
            Err(e) => {
                if shell_ok.is_ok() {
                    Ok(format!("Eject requested for {letter}"))
                } else {
                    Err(format!("Eject failed for {letter}: {}", e.message()))
                }
            }
        }
    }
}

pub fn open_drive_format_dialog(hwnd: HWND, path: &Path) -> Result<(), String> {
    if is_system_drive(path) {
        return Err("Cannot format the system drive".to_string());
    }
    let ch = path
        .to_string_lossy()
        .bytes()
        .next()
        .map(|b| (b as char).to_ascii_uppercase())
        .filter(|c| c.is_ascii_alphabetic())
        .ok_or_else(|| "Invalid drive letter".to_string())?;
    let drive_idx = (ch as u32) - ('A' as u32);
    type ShFormatDriveFn = unsafe extern "system" fn(HWND, u32, u32, u32) -> u32;
    unsafe {
        let lib = windows::Win32::System::LibraryLoader::LoadLibraryW(w!("shell32.dll"))
            .map_err(|e| e.message())?;
        let res = match windows::Win32::System::LibraryLoader::GetProcAddress(lib, s!("SHFormatDrive")) {
            Some(proc_addr) => {
                let f: ShFormatDriveFn = std::mem::transmute(proc_addr);
                let _ = f(hwnd, drive_idx, 0xFFFF, 0);
                Ok(())
            }
            None => Err("Format dialog unavailable".to_string()),
        };
        let _ = windows::Win32::Foundation::FreeLibrary(lib);
        res
    }
}

pub fn open_disk_cleanup(path: &Path) {
    let ch = path
        .to_string_lossy()
        .bytes()
        .next()
        .map(|b| (b as char).to_ascii_uppercase())
        .filter(|c| c.is_ascii_alphabetic());
    if let Some(c) = ch {
        let _ = Command::new("cleanmgr.exe").arg("/d").arg(c.to_string()).spawn();
    }
}

pub fn mount_disk_image(path: &Path) -> Result<Option<PathBuf>, String> {
    let mut escaped = String::with_capacity(path.as_os_str().len() + 4);
    for ch in path.to_string_lossy().chars() {
        match ch {
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => {
                escaped.push(ch);
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    let script = format!(
        "$img = Mount-DiskImage -ImagePath '{escaped}' -PassThru; $vol = $img | Get-Volume | Select-Object -First 1 -ExpandProperty DriveLetter; if ($vol) {{ Write-Output $vol }}"
    );
    let encoded = encode_powershell_command(&script);
    let ps_err = match Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
        .creation_flags_no_window()
        .output()
    {
        Ok(out) if out.status.success() => {
            let letter = String::from_utf8_lossy(&out.stdout)
                .trim()
                .chars()
                .next()
                .filter(|c| c.is_ascii_alphabetic());
            return Ok(letter.map(|c| PathBuf::from(format!("{}:\\", c.to_ascii_uppercase()))));
        }
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => format_tool_spawn_error(
            "Windows PowerShell (powershell.exe)",
            "Ensure Windows PowerShell is installed to mount disk images.",
            &e,
        ),
    };
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | 0x0000_0400,
            lpVerb: w!("mount"),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if ShellExecuteExW(&mut sei).is_ok() {
            return Ok(None);
        }
    }
    Err(if ps_err.is_empty() {
        "Failed to mount disk image".to_string()
    } else {
        ps_err
    })
}

pub fn run_as_admin(path: &Path) -> Result<(), String> {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(wide.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| e.message())
    }
}

pub fn set_as_wallpaper(path: &Path) -> Result<(), String> {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| e.message())
    }
}

pub fn create_shortcut(target: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let _com = super::init_sta();
    let stem = target
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.trim_end_matches(['\\', '/']))
        .filter(|s| !s.is_empty())
        .unwrap_or("Shortcut");
    let base = format!("{stem} - Shortcut");
    let lnk_path = unique_path_in_dir(dest_dir, &base, Some("lnk"));

    let target_w = to_wide_null(&target.to_string_lossy());
    let work_dir_w = target
        .parent()
        .map(|p| to_wide_null(&p.to_string_lossy()))
        .unwrap_or_else(|| vec![0]);
    let lnk_w = to_wide_null(&lnk_path.to_string_lossy());

    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_ALL).map_err(|e| e.message())?;
        link.SetPath(PCWSTR(target_w.as_ptr())).map_err(|e| e.message())?;
        if work_dir_w.len() > 1 {
            let _ = link.SetWorkingDirectory(PCWSTR(work_dir_w.as_ptr()));
        }
        let persist: IPersistFile = link.cast().map_err(|e| e.message())?;
        persist
            .Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| e.message())?;
    }
    Ok(lnk_path)
}

pub fn resolve_shortcut_target(lnk: &Path) -> Option<PathBuf> {
    if !lnk
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("lnk"))
        .unwrap_or(false)
    {
        return None;
    }
    let _com = super::init_sta();
    let lnk_w = to_wide_null(&lnk.to_string_lossy());
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        persist.Load(PCWSTR(lnk_w.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; MAX_PATH as usize];
        if link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).is_ok() {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]);
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

pub fn open_files_with_app(app_path: &Path, files: &[PathBuf]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let resolved_exe = if app_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("lnk"))
        .unwrap_or(false)
    {
        resolve_shortcut_target(app_path).unwrap_or_else(|| app_path.to_path_buf())
    } else {
        app_path.to_path_buf()
    };
    let mut cmd = std::process::Command::new(&resolved_exe);
    cmd.args(files);
    if let Some(work_dir) = files.first().and_then(|p| p.parent()).or_else(|| resolved_exe.parent()) {
        if work_dir.is_dir() {
            cmd.current_dir(work_dir);
        }
    }
    if cmd.spawn().is_ok() {
        return Ok(());
    }
    let app_w = to_wide_null(&app_path.to_string_lossy());
    let params_str = files
        .iter()
        .map(|p| {
            let s = p.to_string_lossy();
            let trimmed = s.trim_end_matches('\\');
            format!("\"{trimmed}\"")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let params_w = to_wide_null(&params_str);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpVerb: w!("open"),
            lpFile: PCWSTR(app_w.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| e.message())
    }
}

const WIN_E_CLSID_SUBKEY: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinEStatus {
    Disabled,
    ActiveCurrent,
    StaleOrMoved(PathBuf),
}

pub fn format_win_e_command(exe: &Path) -> String {
    format!("\"{}\"", exe.to_string_lossy())
}

fn parse_win_e_command_exe(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim_end_matches('\0').trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").trim()
    } else if trimmed.to_ascii_lowercase().ends_with(".exe") {
        trimmed
    } else {
        trimmed.split_whitespace().next().unwrap_or("").trim()
    };
    if exe_str.is_empty() {
        None
    } else {
        Some(PathBuf::from(exe_str))
    }
}

fn normalize_exe_cmp(p: &Path) -> String {
    let s = normalize_cmp_path(p);
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn classify_win_e_command(raw_cmd: Option<&str>, current_exe: Option<&Path>) -> WinEStatus {
    let Some(raw) = raw_cmd else {
        return WinEStatus::Disabled;
    };
    let Some(reg_path) = parse_win_e_command_exe(raw) else {
        return WinEStatus::Disabled;
    };
    if !reg_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("velum")
    {
        return WinEStatus::Disabled;
    }
    if let Some(cur) = current_exe {
        if normalize_exe_cmp(&reg_path) == normalize_exe_cmp(cur) && reg_path.is_file() {
            return WinEStatus::ActiveCurrent;
        }
    }
    WinEStatus::StaleOrMoved(reg_path)
}

fn should_repair_win_e(status: &WinEStatus) -> bool {
    matches!(status, WinEStatus::StaleOrMoved(old_path) if !old_path.is_file())
}

fn read_win_e_command_raw() -> Option<String> {
    let subkey = to_wide_null(&format!(r"{WIN_E_CLSID_SUBKEY}\shell\opennewwindow\command"));
    let mut buf = [0u16; 512];
    let mut cb = (buf.len() * 2) as u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ | windows::Win32::System::Registry::RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut cb),
        )
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    let len = (cb as usize / 2).min(buf.len());
    Some(
        String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string(),
    )
}

pub fn win_e_status() -> WinEStatus {
    let raw = read_win_e_command_raw();
    let cur = std::env::current_exe().ok();
    classify_win_e_command(raw.as_deref(), cur.as_deref())
}

pub fn repair_win_e_if_stale() -> bool {
    if should_repair_win_e(&win_e_status()) {
        set_win_e_explorer_replaced(true).is_ok()
    } else {
        false
    }
}

pub fn is_win_e_explorer_replaced() -> bool {
    match win_e_status() {
        WinEStatus::ActiveCurrent => true,
        WinEStatus::StaleOrMoved(p) => p.is_file(),
        WinEStatus::Disabled => false,
    }
}

unsafe fn set_reg_sz_value(hkey: HKEY, name: PCWSTR, value: &str) -> Result<(), String> {
    let wide = to_wide_null(value);
    let bytes = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2)
    };
    let res = unsafe { RegSetValueExW(hkey, name, None, REG_SZ, Some(bytes)) };
    if res == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("Registry write failed ({})", res.0))
    }
}

pub fn set_win_e_explorer_replaced(enable: bool) -> Result<(), String> {
    if !enable {
        let subkey = to_wide_null(WIN_E_CLSID_SUBKEY);
        let res = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr())) };
        if res == ERROR_SUCCESS || res == ERROR_FILE_NOT_FOUND {
            unsafe {
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
            }
            return Ok(());
        }
        return Err(format!("Failed to restore shortcut ({})", res.0));
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cmd = format_win_e_command(&exe);
    let delegate_w = to_wide_null("DelegateExecute");
    for verb in ["opennewwindow", "open"] {
        let subkey = to_wide_null(&format!(r"{WIN_E_CLSID_SUBKEY}\shell\{verb}\command"));
        let mut hkey = HKEY::default();
        let res = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
        };
        if res != ERROR_SUCCESS {
            return Err(format!("Registry open failed ({})", res.0));
        }
        let write_res = unsafe {
            let r1 = set_reg_sz_value(hkey, PCWSTR::null(), &cmd);
            let r2 = set_reg_sz_value(hkey, PCWSTR(delegate_w.as_ptr()), "");
            let _ = RegCloseKey(hkey);
            r1.and(r2)
        };
        write_res?;
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
    Ok(())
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

    #[test]
    fn system_drive_and_shortcut_roundtrip() {
        let win_dir = std::env::var_os("SystemDrive")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:"));
        assert!(is_system_drive(&win_dir));
        assert!(!is_system_drive(Path::new("Z:\\")));

        let dir = std::env::temp_dir().join(format!("velum_lnk_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("hello.txt");
        std::fs::write(&target, b"velum").unwrap();

        let lnk = create_shortcut(&target, &dir).unwrap();
        assert!(lnk.exists());
        assert_eq!(
            lnk.extension().and_then(|s| s.to_str()).unwrap().to_ascii_lowercase(),
            "lnk"
        );
        let resolved = resolve_shortcut_target(&lnk).unwrap();
        assert!(resolved
            .to_string_lossy()
            .eq_ignore_ascii_case(&target.to_string_lossy()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn win_e_command_quotes_executable_path() {
        let cmd = format_win_e_command(Path::new(r"C:\Program Files\Velum\velum.exe"));
        assert_eq!(cmd, r#""C:\Program Files\Velum\velum.exe""#);
    }

    #[test]
    fn win_e_status_classifies_disabled_active_and_stale_without_registry_mutation() {
        let cur_exe = std::env::current_exe().unwrap();
        assert_eq!(classify_win_e_command(None, Some(&cur_exe)), WinEStatus::Disabled);
        assert_eq!(classify_win_e_command(Some(""), Some(&cur_exe)), WinEStatus::Disabled);
        assert_eq!(
            classify_win_e_command(Some(r#""C:\Windows\explorer.exe""#), Some(&cur_exe)),
            WinEStatus::Disabled
        );

        let active_cmd = format_win_e_command(&cur_exe);
        assert_eq!(
            classify_win_e_command(Some(&active_cmd), Some(&cur_exe)),
            WinEStatus::ActiveCurrent
        );
        assert!(!should_repair_win_e(&WinEStatus::ActiveCurrent));
        assert!(!should_repair_win_e(&WinEStatus::Disabled));

        let missing_old = PathBuf::from(r"C:\__velum_missing_dir__\old\velum.exe");
        let stale_cmd = format_win_e_command(&missing_old);
        let stale_status = classify_win_e_command(Some(&stale_cmd), Some(&cur_exe));
        assert_eq!(stale_status, WinEStatus::StaleOrMoved(missing_old));
        assert!(should_repair_win_e(&stale_status));

        let dir = std::env::temp_dir().join(format!("velum_wine_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let other_velum = dir.join("velum.exe");
        std::fs::write(&other_velum, b"stub").unwrap();
        let other_cmd = format_win_e_command(&other_velum);
        let other_status = classify_win_e_command(Some(&other_cmd), Some(&cur_exe));
        assert_eq!(other_status, WinEStatus::StaleOrMoved(other_velum));
        assert!(!should_repair_win_e(&other_status));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_tool_errors_are_clear_and_actionable() {
        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        let msg = format_tool_spawn_error(
            "Windows Terminal (wt.exe)",
            "Install Windows Terminal from Microsoft Store.",
            &not_found,
        );
        assert!(msg.contains("wt.exe"));
        assert!(msg.contains("was not found"));
        assert!(msg.contains("Install Windows Terminal"));
        assert!(!msg.contains("os error 2"));
    }

    #[test]
    fn reads_ntfs_permissions_and_queries_recycle_bin_stats() {
        let dir = std::env::temp_dir().join(format!("velum_acl_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("perm.txt");
        std::fs::write(&file, b"acl check").unwrap();

        let perms = read_ntfs_permissions(&file).unwrap();
        assert!(!perms.owner.is_empty());
        assert!(!perms.entries.is_empty());
        assert!(perms.entries.iter().any(|e| e.access_kind == "Allow"));

        let stats = query_recycle_bin_stats();
        assert!(stats.total_items >= 0);
        assert!(stats.total_bytes >= 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycle_restore_matcher_handles_disk_and_original_paths() {
        let disk = normalize_cmp_path(Path::new(r"C:\$Recycle.Bin\S-1-5-21-1\$RABC123.txt"));
        assert!(recycle_path_matches_item(
            &normalize_cmp_path(Path::new(r"C:\$Recycle.Bin\S-1-5-21-1\$RABC123.txt")),
            &disk,
            r"C:\Users\Demo\Desktop",
            "notes",
            "notes.txt",
        ));
        assert!(recycle_path_matches_item(
            &normalize_cmp_path(Path::new(r"C:\Users\Demo\Desktop\notes.txt")),
            &disk,
            r"C:\Users\Demo\Desktop",
            "notes",
            "notes.txt",
        ));
        assert!(!recycle_path_matches_item(
            &normalize_cmp_path(Path::new(r"C:\Users\Demo\Desktop\other.txt")),
            &disk,
            r"C:\Users\Demo\Desktop",
            "notes",
            "notes.txt",
        ));
    }
}
