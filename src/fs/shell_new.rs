use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryValueExW, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::PCWSTR;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Clone, Debug)]
pub enum ShellNewAction {
    EmptyFile,
    CopyTemplate(PathBuf),
    Data(Vec<u8>),
    Command(String),
    Shortcut,
}

#[derive(Clone, Debug)]
pub struct ShellNewItem {
    pub ext: String,
    pub label: String,
    pub default_base: String,
    pub icon_key: String,
    pub action: ShellNewAction,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn expand_env(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let var: String = chars[i + 1..i + 1 + end].iter().collect();
                if let Some(val) = std::env::var_os(&var) {
                    out.push_str(&val.to_string_lossy());
                } else {
                    out.push('%');
                    out.push_str(&var);
                    out.push('%');
                }
                i += end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn read_reg_string(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk_w = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk_w.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let vn_w = to_wide(value_name);
        let vn_ptr = if value_name.is_empty() { PCWSTR::null() } else { PCWSTR(vn_w.as_ptr()) };
        let mut typ = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        if RegQueryValueExW(hkey, vn_ptr, None, Some(&mut typ), None, Some(&mut len)).is_err() || len == 0 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let ok = RegQueryValueExW(hkey, vn_ptr, None, Some(&mut typ), Some(buf.as_mut_ptr()), Some(&mut len)).is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || (typ != REG_SZ && typ != REG_EXPAND_SZ) {
            return None;
        }
        let u16s: Vec<u16> = buf[..(len as usize).min(buf.len())]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let s = String::from_utf16_lossy(&u16s).trim().to_string();
        if s.is_empty() {
            None
        } else if typ == REG_EXPAND_SZ {
            Some(expand_env(&s))
        } else {
            Some(s)
        }
    }
}

fn read_reg_multi_sz(root: HKEY, subkey: &str, value_name: &str) -> Vec<String> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk_w = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk_w.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return Vec::new();
        }
        let vn_w = to_wide(value_name);
        let mut typ = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        if RegQueryValueExW(hkey, PCWSTR(vn_w.as_ptr()), None, Some(&mut typ), None, Some(&mut len)).is_err() || len == 0 {
            let _ = RegCloseKey(hkey);
            return Vec::new();
        }
        let mut buf = vec![0u8; len as usize];
        let ok = RegQueryValueExW(hkey, PCWSTR(vn_w.as_ptr()), None, Some(&mut typ), Some(buf.as_mut_ptr()), Some(&mut len)).is_ok();
        let _ = RegCloseKey(hkey);
        if !ok || typ != REG_MULTI_SZ {
            return Vec::new();
        }
        let u16s: Vec<u16> = buf[..(len as usize).min(buf.len())]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        u16s.split(|&c| c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf16_lossy(s))
            .collect()
    }
}

fn read_reg_binary(root: HKEY, subkey: &str, value_name: &str) -> Option<Vec<u8>> {
    unsafe {
        let mut hkey = HKEY::default();
        let sk_w = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk_w.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let vn_w = to_wide(value_name);
        let mut typ = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        if RegQueryValueExW(hkey, PCWSTR(vn_w.as_ptr()), None, Some(&mut typ), None, Some(&mut len)).is_err() || len == 0 {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let ok = RegQueryValueExW(hkey, PCWSTR(vn_w.as_ptr()), None, Some(&mut typ), Some(buf.as_mut_ptr()), Some(&mut len)).is_ok();
        let _ = RegCloseKey(hkey);
        if ok {
            buf.truncate(len as usize);
            Some(buf)
        } else {
            None
        }
    }
}

fn reg_value_exists(root: HKEY, subkey: &str, value_name: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sk_w = to_wide(subkey);
        if RegOpenKeyExW(root, PCWSTR(sk_w.as_ptr()), Some(0), KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let vn_w = to_wide(value_name);
        let ok = RegQueryValueExW(hkey, PCWSTR(vn_w.as_ptr()), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

fn resolve_template_file(name: &str) -> Option<PathBuf> {
    let expanded = expand_env(name);
    let p = PathBuf::from(&expanded);
    if p.is_absolute() && p.is_file() {
        return Some(p);
    }
    let mut dirs = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(pd).join("Microsoft").join("Windows").join("Templates"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(ad).join("Microsoft").join("Windows").join("Templates"));
    }
    if let Some(wr) = std::env::var_os("SystemRoot") {
        dirs.push(PathBuf::from(wr).join("ShellNew"));
    }
    for d in dirs {
        let cand = d.join(&expanded);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn load_indirect_label(spec: &str) -> Option<String> {
    let w_in = to_wide(spec);
    let mut out = [0u16; 260];
    unsafe {
        if SHLoadIndirectString(PCWSTR(w_in.as_ptr()), &mut out, None).is_ok() {
            let end = out.iter().position(|&c| c == 0).unwrap_or(out.len());
            let s = String::from_utf16_lossy(&out[..end]).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn friendly_label_for_ext(ext: &str, prog_id: Option<&str>) -> String {
    match ext {
        "txt" => return "Text Document".into(),
        "bmp" => return "Bitmap image".into(),
        "lnk" => return "Shortcut".into(),
        _ => {}
    }
    if let Some(pid) = prog_id {
        if let Some(def) = read_reg_string(HKEY_CLASSES_ROOT, pid, "") {
            let trimmed = def.trim();
            if let Some(resolved) = trimmed.starts_with('@').then(|| load_indirect_label(trimmed)).flatten() {
                return resolved;
            }
            if !trimmed.is_empty() && !trimmed.starts_with('@') {
                return trimmed.to_string();
            }
        }
    }
    match ext {
        "rtf" => "Rich Text Document".into(),
        "ps1" => "PowerShell Script".into(),
        "md" => "Markdown Document".into(),
        "zip" => "Compressed (zipped) Folder".into(),
        other => format!("{} File", other.to_ascii_uppercase()),
    }
}

fn parse_classic_shell_new(ext_dot: &str) -> Option<ShellNewItem> {
    let ext = ext_dot.trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() || matches!(ext.as_str(), "library-ms" | "contact" | "folder") {
        return None;
    }
    let prog_id = read_reg_string(HKEY_CLASSES_ROOT, ext_dot, "");
    let direct_key = format!("{ext_dot}\\ShellNew");
    let nested_key = prog_id.as_deref().map(|p| format!("{ext_dot}\\{p}\\ShellNew"));
    let pid_key = prog_id.as_deref().map(|p| format!("{p}\\ShellNew"));

    let sn_key = [Some(direct_key), nested_key, pid_key]
        .into_iter()
        .flatten()
        .find(|k| unsafe {
            let mut hk = HKEY::default();
            let w = to_wide(k);
            if RegOpenKeyExW(HKEY_CLASSES_ROOT, PCWSTR(w.as_ptr()), Some(0), KEY_READ, &mut hk).is_ok() {
                let _ = RegCloseKey(hk);
                true
            } else {
                false
            }
        })?;

    let action = if ext == "lnk" {
        ShellNewAction::Shortcut
    } else if let Some(cmd) = read_reg_string(HKEY_CLASSES_ROOT, &sn_key, "Command")
        .or_else(|| read_reg_string(HKEY_CLASSES_ROOT, &sn_key, "command"))
    {
        ShellNewAction::Command(cmd)
    } else if let Some(file_name) = read_reg_string(HKEY_CLASSES_ROOT, &sn_key, "FileName") {
        if let Some(src) = resolve_template_file(&file_name) {
            ShellNewAction::CopyTemplate(src)
        } else {
            ShellNewAction::EmptyFile
        }
    } else if let Some(data) = read_reg_binary(HKEY_CLASSES_ROOT, &sn_key, "Data") {
        ShellNewAction::Data(data)
    } else if reg_value_exists(HKEY_CLASSES_ROOT, &sn_key, "NullFile") {
        ShellNewAction::EmptyFile
    } else {
        return None;
    };

    let label = friendly_label_for_ext(&ext, prog_id.as_deref());
    let default_base = format!("New {label}");
    Some(ShellNewItem {
        icon_key: format!("ext_lg:{ext}"),
        ext,
        label,
        default_base,
        action,
    })
}

fn extract_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let idx = tag.find(&needle)?;
    let rest = &tag[idx + needle.len()..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn parse_appx_shell_new(xml: &str, pkg_root: &Path, seen: &mut HashSet<String>, out: &mut Vec<ShellNewItem>) {
    let mut rest = xml;
    while let Some(pos) = rest.find("ShellNewFileName=") {
        let before = &rest[..pos];
        let tag_start = before.rfind('<').unwrap_or(0);
        let after = &rest[tag_start..];
        let Some(tag_end_rel) = after.find('>') else {
            break;
        };
        let tag = &after[..tag_end_rel + 1];
        let close_start = tag_start + tag_end_rel + 1;
        let ext_raw = rest[close_start..]
            .find('<')
            .map(|i| rest[close_start..close_start + i].trim())
            .unwrap_or("");
        rest = &rest[close_start..];

        let ext = ext_raw.trim_start_matches('.').to_ascii_lowercase();
        if ext.is_empty() || matches!(ext.as_str(), "library-ms" | "contact" | "folder") || seen.contains(&ext) {
            continue;
        }
        let file_rel = extract_attr(tag, "uap4:ShellNewFileName")
            .or_else(|| extract_attr(tag, "ShellNewFileName"))
            .unwrap_or("");
        let tpl = if !file_rel.is_empty() {
            let p = pkg_root.join(file_rel);
            p.is_file().then_some(p)
        } else {
            None
        };
        let prog_id = read_reg_string(HKEY_CLASSES_ROOT, &format!(".{ext}"), "");
        let label = friendly_label_for_ext(&ext, prog_id.as_deref());
        let default_base = format!("New {label}");
        seen.insert(ext.clone());
        out.push(ShellNewItem {
            icon_key: format!("ext_lg:{ext}"),
            ext,
            label,
            default_base,
            action: match tpl {
                Some(p) => ShellNewAction::CopyTemplate(p),
                None => ShellNewAction::EmptyFile,
            },
        });
    }
}

pub fn discover_shell_new_items() -> Vec<ShellNewItem> {
    let mut items = Vec::new();
    let mut seen = HashSet::new();

    let mut exts = read_reg_multi_sz(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Discardable\PostSetup\ShellNew",
        "Classes",
    );
    for common in [".lnk", ".ahk", ".gdoc", ".gsheet", ".gslides", ".txt", ".bmp", ".rtf", ".docx", ".xlsx", ".pptx"] {
        if !exts.iter().any(|e| e.eq_ignore_ascii_case(common)) {
            exts.push(common.to_string());
        }
    }
    for ext_dot in exts {
        if !ext_dot.starts_with('.') {
            continue;
        }
        let low = ext_dot.trim_start_matches('.').to_ascii_lowercase();
        if seen.contains(&low) {
            continue;
        }
        if let Some(item) = parse_classic_shell_new(&ext_dot) {
            seen.insert(item.ext.clone());
            items.push(item);
        }
    }

    unsafe {
        let mut h_pkgs = HKEY::default();
        let pkg_root_key = to_wide(
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        );
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(pkg_root_key.as_ptr()), Some(0), KEY_READ, &mut h_pkgs).is_ok() {
            let mut idx = 0u32;
            let mut name_buf = [0u16; 260];
            loop {
                let mut name_len = name_buf.len() as u32;
                let st = RegEnumKeyExW(
                    h_pkgs,
                    idx,
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    None,
                    None,
                    None,
                );
                idx += 1;
                if st.is_err() {
                    break;
                }
                let pkg_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                if let Some(root_str) = read_reg_string(
                    HKEY_CURRENT_USER,
                    &format!(
                        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\{pkg_name}"
                    ),
                    "PackageRootFolder",
                ) {
                    let root = PathBuf::from(root_str);
                    let manifest_path = root.join("AppxManifest.xml");
                    if let Ok(xml) = std::fs::read_to_string(&manifest_path) {
                        if xml.contains("ShellNewFileName") {
                            parse_appx_shell_new(&xml, &root, &mut seen, &mut items);
                        }
                    }
                }
            }
            let _ = RegCloseKey(h_pkgs);
        }
    }

    items.sort_by(|a, b| {
        let a_sc = a.ext == "lnk";
        let b_sc = b.ext == "lnk";
        match (a_sc, b_sc) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()),
        }
    });
    items
}

fn unique_target_path(dir: &Path, base: &str, ext: &str) -> Result<PathBuf, String> {
    let first = if ext.is_empty() {
        dir.join(base)
    } else {
        dir.join(format!("{base}.{ext}"))
    };
    if !first.exists() {
        return Ok(first);
    }
    for i in 2..=9999 {
        let cand = if ext.is_empty() {
            dir.join(format!("{base} ({i})"))
        } else {
            dir.join(format!("{base} ({i}).{ext}"))
        };
        if !cand.exists() {
            return Ok(cand);
        }
    }
    Err("Too many existing items with that name".to_string())
}

fn split_command_line(cmd: &str) -> Option<(String, Vec<String>)> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = cmd.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    if args.is_empty() {
        None
    } else {
        let exe = args.remove(0);
        Some((exe, args))
    }
}

pub fn create_shell_new_item(dir: &Path, item: &ShellNewItem) -> Result<Option<PathBuf>, String> {
    match &item.action {
        ShellNewAction::EmptyFile => {
            let path = unique_target_path(dir, &item.default_base, &item.ext)?;
            std::fs::write(&path, []).map_err(|e| e.to_string())?;
            Ok(Some(path))
        }
        ShellNewAction::CopyTemplate(src) => {
            let path = unique_target_path(dir, &item.default_base, &item.ext)?;
            std::fs::copy(src, &path).map_err(|e| e.to_string())?;
            Ok(Some(path))
        }
        ShellNewAction::Data(bytes) => {
            let path = unique_target_path(dir, &item.default_base, &item.ext)?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            Ok(Some(path))
        }
        ShellNewAction::Shortcut => {
            let mut c = Command::new("rundll32.exe");
            c.arg("appwiz.cpl,NewLinkHere").arg(dir);
            #[cfg(target_os = "windows")]
            c.creation_flags(0x0800_0000);
            c.spawn().map_err(|e| e.to_string())?;
            Ok(None)
        }
        ShellNewAction::Command(template) => {
            let target = unique_target_path(dir, &item.default_base, &item.ext)?;
            let target_quoted = format!("\"{}\"", target.to_string_lossy());
            let exp = expand_env(template);
            let expanded = if exp.contains("\"%1\"") {
                exp.replace("\"%1\"", &target_quoted)
            } else {
                exp.replace("%1", &target_quoted)
            };
            let (exe, args) = split_command_line(&expanded).ok_or_else(|| "Invalid command".to_string())?;
            let mut c = Command::new(exe);
            c.args(args).current_dir(dir);
            #[cfg(target_os = "windows")]
            c.creation_flags(0x0800_0000);
            let mut child = c.spawn().map_err(|e| e.to_string())?;
            for _ in 0..6 {
                if child.try_wait().ok().flatten().is_some() || target.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Ok(Some(target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_appx_shell_new_entry() {
        let xml = r#"<uap:FileType uap4:ShellNewFileName="Assets\NewTextDocument.txt" uap4:ShellNewDisplayName="ms-resource:Resources/ShellNewDisplayName_Txt">.txt</uap:FileType>"#;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        parse_appx_shell_new(xml, Path::new(r"C:\FakePkg"), &mut seen, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].ext, "txt");
        assert_eq!(out[0].label, "Text Document");
        assert_eq!(out[0].icon_key, "ext_lg:txt");
    }

    #[test]
    fn splits_quoted_command_line() {
        let (exe, args) = split_command_line(r#""C:\Program Files\App\app.exe" --new="C:\My Dir\foo.gdoc""#).unwrap();
        assert_eq!(exe, r"C:\Program Files\App\app.exe");
        assert_eq!(args, vec![r"--new=C:\My Dir\foo.gdoc"]);
    }
}
