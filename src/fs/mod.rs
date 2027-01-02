pub mod archive;
pub mod hash;
pub mod inflate;
pub mod ops;
pub mod search;
pub mod shell_new;
pub mod shell_verbs;
pub mod transfer;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::{Condvar, Mutex, RwLock};
use windows::Win32::Foundation::{CloseHandle, FILETIME, FreeLibrary, HANDLE, INVALID_HANDLE_VALUE, MAX_PATH, PROPERTYKEY, SIZE, WAIT_OBJECT_0};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::NetworkManagement::WNet::{
    NETRESOURCEW, RESOURCE_CONNECTED, RESOURCE_GLOBALNET, RESOURCE_REMEMBERED, RESOURCETYPE_DISK,
    RESOURCEUSAGE_CONTAINER, RESOURCEUSAGE_NONE, WNetAddConnection2W, WNetCloseEnum,
    WNetEnumResourceW, WNetOpenEnumW,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Audio_EncodingBitrate, PKEY_DateModified, PKEY_Media_Duration, PKEY_Size,
    PKEY_Video_FrameHeight, PKEY_Video_FrameWidth,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
    FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_INFORMATION,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDiskFreeSpaceExW,
    GetDriveTypeW, GetFileAttributesExW, GetFileAttributesW, GetFileExInfoStandard,
    GetLogicalDriveStringsW, GetVolumeInformationW, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
    ReadDirectoryChangesW, WIN32_FILE_ATTRIBUTE_DATA, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, IPersistFile, IStream, STGM,
};
use windows::Win32::System::IO::GetOverlappedResult;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects};

pub(crate) struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub(crate) fn init_sta() -> ComGuard {
    unsafe { ComGuard(CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok()) }
}
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, BHID_Stream, FOLDERID_ComputerFolder, FOLDERID_Desktop, FOLDERID_Documents,
    FOLDERID_Downloads, FOLDERID_Music, FOLDERID_NetworkFolder, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_RecycleBinFolder, FOLDERID_Videos, IEnumShellItems, IShellItem,
    IShellItem2, IShellItemImageFactory, IShellLinkW, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
    SHGSI_ICON, SHGSI_LARGEICON, SHGSI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList,
    SHGetKnownFolderItem, SHGetKnownFolderPath, SHGetStockIconInfo, SHIL_EXTRALARGE, SHIL_JUMBO,
    SHQUERYRBINFO, SHQueryRecycleBinW, SHSTOCKICONID, SHSTOCKICONINFO,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEFORADDRESSBAR, SIID_DRIVEFIXED, SIID_FOLDER, SIID_RECYCLER,
    SIID_RECYCLERFULL, SIID_STUFFEDFOLDER, SIID_WORLD, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
    SLGP_RAWPATH, ShellLink,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR, w};

use crate::fs::search::now_unix_secs;
use crate::platform::{post_wake, to_wide_null};
use crate::theme::{self, Color};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Folder,
    Image,
    Video,
    Audio,
    Code,
    Document,
    Sheet,
    Pdf,
    Archive,
    App,
    File,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Code => "Code",
            Self::Document => "Document",
            Self::Sheet => "Spreadsheet",
            Self::Pdf => "PDF",
            Self::Archive => "Archive",
            Self::App => "Application",
            Self::File => "File",
        }
    }

    pub fn from_query_token(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "folder" | "dir" => Some(Self::Folder),
            "image" | "img" | "photo" => Some(Self::Image),
            "video" | "vid" => Some(Self::Video),
            "audio" | "music" => Some(Self::Audio),
            "code" | "src" => Some(Self::Code),
            "doc" | "document" | "text" => Some(Self::Document),
            "sheet" | "excel" | "csv" => Some(Self::Sheet),
            "pdf" => Some(Self::Pdf),
            "archive" | "zip" => Some(Self::Archive),
            "app" | "exe" => Some(Self::App),
            _ => None,
        }
    }

    pub fn icon_glyph(self) -> &'static str {
        match self {
            Self::Folder => theme::icons::FOLDER,
            Self::Image => theme::icons::IMAGE,
            Self::Video => theme::icons::VIDEO,
            Self::Audio => theme::icons::AUDIO,
            Self::Code => theme::icons::CODE,
            Self::Document | Self::Pdf => theme::icons::DOCUMENT,
            Self::Sheet => theme::icons::LIST,
            Self::Archive => theme::icons::ARCHIVE,
            Self::App => theme::icons::COMMAND,
            Self::File => theme::icons::FILE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileTag {
    Important,
    Work,
    Personal,
    Urgent,
    Archive,
}

impl FileTag {
    pub const ALL: [FileTag; 5] = [
        FileTag::Important,
        FileTag::Work,
        FileTag::Personal,
        FileTag::Urgent,
        FileTag::Archive,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Important => "Important",
            Self::Work => "Work",
            Self::Personal => "Personal",
            Self::Urgent => "Urgent",
            Self::Archive => "Archive",
        }
    }

    pub fn color(self) -> Color {
        match self {
            Self::Important => theme::ACCENT_RED,
            Self::Work => theme::ACCENT_CYAN,
            Self::Personal => theme::ACCENT_GREEN,
            Self::Urgent => theme::ACCENT_AMBER,
            Self::Archive => theme::ACCENT_PURPLE,
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "important" | "red" => Some(Self::Important),
            "work" | "blue" | "cyan" => Some(Self::Work),
            "personal" | "green" => Some(Self::Personal),
            "urgent" | "yellow" | "amber" => Some(Self::Urgent),
            "archive" | "purple" => Some(Self::Archive),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudSyncState {
    None,
    OnlineOnly,
    LocallyAvailable,
    AlwaysLocal,
}

impl CloudSyncState {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::OnlineOnly => "Available online only",
            Self::LocallyAvailable => "Available on this device",
            Self::AlwaysLocal => "Always keep on this device",
        }
    }

    pub fn from_attrs(attrs: u32) -> Self {
        const ATTR_OFFLINE: u32 = 0x0000_1000;
        const ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const ATTR_PINNED: u32 = 0x0008_0000;
        const ATTR_UNPINNED: u32 = 0x0010_0000;
        const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

        if (attrs & (ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN | ATTR_OFFLINE)) != 0 {
            Self::OnlineOnly
        } else if (attrs & ATTR_PINNED) != 0 {
            Self::AlwaysLocal
        } else if (attrs & ATTR_UNPINNED) != 0 {
            Self::LocallyAvailable
        } else {
            Self::None
        }
    }
}

pub fn file_cloud_state(path: &Path) -> CloudSyncState {
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if attrs == INVALID_FILE_ATTRIBUTES {
            CloudSyncState::None
        } else {
            CloudSyncState::from_attrs(attrs)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudProvider {
    OneDrive,
    GoogleDrive,
    ICloud,
    Dropbox,
    Box,
    Mega,
    Nextcloud,
    OwnCloud,
    PCloud,
    ProtonDrive,
    SynologyDrive,
    Other,
}

impl CloudProvider {
    pub fn from_name(name: &str) -> Self {
        let l = name.to_ascii_lowercase();
        if l.contains("onedrive") {
            Self::OneDrive
        } else if l.contains("google") {
            Self::GoogleDrive
        } else if l.contains("icloud") {
            Self::ICloud
        } else if l.contains("dropbox") {
            Self::Dropbox
        } else if l == "box" || l.starts_with("box ") {
            Self::Box
        } else if l.contains("mega") {
            Self::Mega
        } else if l.contains("nextcloud") {
            Self::Nextcloud
        } else if l.contains("owncloud") {
            Self::OwnCloud
        } else if l.contains("pcloud") {
            Self::PCloud
        } else if l.contains("proton") {
            Self::ProtonDrive
        } else if l.contains("synology") {
            Self::SynologyDrive
        } else {
            Self::Other
        }
    }
}

#[derive(Clone, Debug)]
pub struct CloudDriveInfo {
    pub name: String,
    pub provider: CloudProvider,
    pub path: PathBuf,
    pub account_label: Option<String>,
    pub icon_spec: Option<String>,
    pub is_sync_root: bool,
    pub is_virtual_drive: bool,
    pub launch_exe: Option<PathBuf>,
    pub quota_used_bytes: Option<u64>,
    pub quota_total_bytes: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub display_rel: String,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_reparse: bool,
    pub size: u64,
    pub modified_unix: u64,
    pub modified_label: String,
    pub size_label: String,
    pub kind: FileKind,
    pub ext: String,
    pub tag: Option<FileTag>,
    pub cloud_state: CloudSyncState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    ExternalUsb,
    Optical,
    Network,
    RamDisk,
    Unknown,
}

impl DriveKind {
    pub fn is_ejectable(self) -> bool {
        matches!(self, Self::Removable | Self::ExternalUsb | Self::Optical)
    }
}

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub kind: DriveKind,
    pub is_ejectable: bool,
    pub fs_name: String,
}

#[derive(Clone, Debug)]
pub struct KnownPlaces {
    pub home: PathBuf,
    pub desktop: PathBuf,
    pub downloads: PathBuf,
    pub documents: PathBuf,
    pub pictures: PathBuf,
    pub music: PathBuf,
    pub videos: PathBuf,
    pub repos: Option<PathBuf>,
    pub cloud_drives: Vec<CloudDriveInfo>,
    pub drives: Vec<DriveInfo>,
}

fn known_folder_path(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.as_ptr() as *const _));
        s.filter(|v| !v.is_empty()).map(PathBuf::from)
    }
}

pub fn discover_places_fast() -> KnownPlaces {
    let sys_drive = std::env::var_os("SystemDrive")
        .map(|d| format!("{}\\", d.to_string_lossy().trim_end_matches(['\\', '/'])))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let home = known_folder_path(&FOLDERID_Profile)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or(sys_drive);
    let desktop = known_folder_path(&FOLDERID_Desktop).unwrap_or_else(|| home.join("Desktop"));
    let downloads = known_folder_path(&FOLDERID_Downloads).unwrap_or_else(|| home.join("Downloads"));
    let documents = known_folder_path(&FOLDERID_Documents).unwrap_or_else(|| home.join("Documents"));
    let pictures = known_folder_path(&FOLDERID_Pictures).unwrap_or_else(|| home.join("Pictures"));
    let music = known_folder_path(&FOLDERID_Music).unwrap_or_else(|| home.join("Music"));
    let videos = known_folder_path(&FOLDERID_Videos).unwrap_or_else(|| home.join("Videos"));

    let repos_candidates = [
        home.join("repos"),
        home.join("source").join("repos"),
        documents.join("Projects"),
    ];
    let repos = repos_candidates.into_iter().find(|p| p.is_dir());
    let drives = enumerate_drives();

    KnownPlaces {
        home,
        desktop,
        downloads,
        documents,
        pictures,
        music,
        videos,
        repos,
        cloud_drives: Vec::new(),
        drives,
    }
}

pub fn discover_places() -> KnownPlaces {
    let sys_drive = std::env::var_os("SystemDrive")
        .map(|d| format!("{}\\", d.to_string_lossy().trim_end_matches(['\\', '/'])))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let home = known_folder_path(&FOLDERID_Profile)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or(sys_drive);
    let desktop = known_folder_path(&FOLDERID_Desktop).unwrap_or_else(|| home.join("Desktop"));
    let downloads = known_folder_path(&FOLDERID_Downloads).unwrap_or_else(|| home.join("Downloads"));
    let documents = known_folder_path(&FOLDERID_Documents).unwrap_or_else(|| home.join("Documents"));
    let pictures = known_folder_path(&FOLDERID_Pictures).unwrap_or_else(|| home.join("Pictures"));
    let music = known_folder_path(&FOLDERID_Music).unwrap_or_else(|| home.join("Music"));
    let videos = known_folder_path(&FOLDERID_Videos).unwrap_or_else(|| home.join("Videos"));

    let repos_candidates = [
        home.join("repos"),
        home.join("source").join("repos"),
        documents.join("Projects"),
    ];
    let repos = repos_candidates.into_iter().find(|p| p.is_dir());

    let drives = enumerate_drives();
    let (cloud_drives, mtp_devices) = std::thread::scope(|s| {
        let h1 = s.spawn(|| discover_cloud_drives(&home, &drives));
        let h2 = s.spawn(enumerate_mtp_devices);
        (
            h1.join().unwrap_or_default(),
            h2.join().unwrap_or_default(),
        )
    });
    let mut drives = drives;
    for (idx, (name, parsing_path)) in mtp_devices.into_iter().enumerate() {
        drives.push(DriveInfo {
            id: format!("mtp-{idx}"),
            label: name,
            path: PathBuf::from(&parsing_path),
            free_bytes: 0,
            total_bytes: 0,
            kind: DriveKind::Removable,
            is_ejectable: false,
            fs_name: "MTP".to_string(),
        });
    }

    KnownPlaces {
        home,
        desktop,
        downloads,
        documents,
        pictures,
        music,
        videos,
        repos,
        cloud_drives,
        drives,
    }
}

pub fn enumerate_drives() -> Vec<DriveInfo> {
    let mut drives = Vec::new();
    unsafe {
        let mut buf = [0u16; 512];
        let len = GetLogicalDriveStringsW(Some(&mut buf));
        if len == 0 {
            return drives;
        }
        let mut idx = 0usize;
        let max = (len as usize).min(buf.len());
        while idx < max && buf[idx] != 0 {
            let end = buf[idx..max].iter().position(|&c| c == 0).unwrap_or(0);
            if end == 0 {
                break;
            }
            let root_str = String::from_utf16_lossy(&buf[idx..idx + end]);
            let root_w = to_wide_null(&root_str);

            let drive_type = GetDriveTypeW(PCWSTR(root_w.as_ptr()));
            let kind = match drive_type {
                2 => DriveKind::Removable,
                3 => {
                    if ops::is_usb_or_sd_fixed_drive(&root_str) {
                        DriveKind::ExternalUsb
                    } else {
                        DriveKind::Fixed
                    }
                }
                4 => DriveKind::Network,
                5 => DriveKind::Optical,
                6 => DriveKind::RamDisk,
                _ => DriveKind::Unknown,
            };

            let (vol, fs_name, free_avail, total) = if kind == DriveKind::Network {
                (String::new(), String::new(), 0u64, 0u64)
            } else {
                let mut vol_name = [0u16; 128];
                let mut fs_buf = [0u16; 32];
                let ok = GetVolumeInformationW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut vol_name),
                    None,
                    None,
                    None,
                    Some(&mut fs_buf),
                )
                .is_ok();
                let vol = if ok {
                    let vend = vol_name.iter().position(|&c| c == 0).unwrap_or(0);
                    String::from_utf16_lossy(&vol_name[..vend])
                } else {
                    String::new()
                };
                let fs_name = if ok {
                    let fend = fs_buf.iter().position(|&c| c == 0).unwrap_or(0);
                    String::from_utf16_lossy(&fs_buf[..fend])
                } else {
                    String::new()
                };

                let mut free_avail = 0u64;
                let mut total = 0u64;
                let _ = GetDiskFreeSpaceExW(
                    PCWSTR(root_w.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total),
                    None,
                );
                (vol, fs_name, free_avail, total)
            };

            let letter = root_str.trim_end_matches('\\');
            let label = if vol.is_empty() {
                match kind {
                    DriveKind::Removable => format!("USB Drive ({letter})"),
                    DriveKind::ExternalUsb => format!("External Drive ({letter})"),
                    DriveKind::Optical => format!("CD/DVD Drive ({letter})"),
                    DriveKind::Network => format!("Network Drive ({letter})"),
                    _ => format!("Local Disk ({letter})"),
                }
            } else {
                format!("{vol} ({letter})")
            };
            let path = PathBuf::from(&root_str);
            let is_ejectable = kind.is_ejectable() && !ops::is_system_drive(&path);
            drives.push(DriveInfo {
                id: format!("drive-{}", letter.to_ascii_lowercase()),
                label,
                path,
                free_bytes: free_avail,
                total_bytes: total,
                kind,
                is_ejectable,
                fs_name,
            });

            idx += end + 1;
        }
    }
    drives
}

pub fn classify_ext_lower(ext: &str) -> FileKind {
    match ext {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "svg" | "tif" | "tiff" | "avif" => {
            FileKind::Image
        }
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" => FileKind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => FileKind::Audio,
        "rs" | "c" | "h" | "cpp" | "hpp" | "py" | "js" | "ts" | "tsx" | "jsx" | "go" | "java"
        | "cs" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "scss" | "sh"
        | "ps1" | "bat" | "cmd" | "ahk" | "sql" | "zig" | "lua" | "md" => FileKind::Code,
        "pdf" => FileKind::Pdf,
        "xlsx" | "xls" | "csv" | "tsv" | "ods" => FileKind::Sheet,
        "txt" | "doc" | "docx" | "rtf" | "odt" | "log" | "ini" | "cfg" | "conf" => FileKind::Document,
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "zst" | "bz2" => FileKind::Archive,
        "exe" | "msi" | "appx" | "msix" | "lnk" => FileKind::App,
        _ => FileKind::File,
    }
}

pub fn classify_extension(name: &str) -> FileKind {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    classify_ext_lower(&ext)
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    const PB: f64 = TB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (b / KB) < 1023.5 {
        format!("{:.0} KB", b / KB)
    } else if (b / MB) < 1023.95 {
        format!("{:.1} MB", b / MB)
    } else if (b / GB) < 1023.995 {
        format!("{:.2} GB", b / GB)
    } else if (b / TB) < 1023.995 {
        format!("{:.2} TB", b / TB)
    } else {
        format!("{:.2} PB", b / PB)
    }
}

pub fn format_eta_secs(secs: u64) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{h}h {m}m")
    } else if secs >= 60 {
        let m = secs / 60;
        let s = secs % 60;
        format!("{m}m {s}s")
    } else {
        format!("{secs}s")
    }
}

pub fn format_drive_part(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        let tb = b / TB;
        if tb >= 10.0 { format!("{tb:.0} TB") } else { format!("{tb:.2} TB") }
    } else {
        let gb = b / GB;
        if gb >= 10.0 { format!("{gb:.0} GB") } else { format!("{gb:.1} GB") }
    }
}

pub fn format_drive_space(free_bytes: u64, total_bytes: u64) -> String {
    if total_bytes == 0 {
        return "Ready".into();
    }
    format!("{} free of {}", format_drive_part(free_bytes), format_drive_part(total_bytes))
}

#[inline]
fn filetime_to_unix(ft: FILETIME) -> u64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    ticks.saturating_sub(116_444_736_000_000_000) / 10_000_000
}

#[inline]
fn win32_local_offset_secs(unix_secs: u64) -> Option<i64> {
    use windows::Win32::Foundation::SYSTEMTIME;
    let ticks = unix_secs.saturating_add(11_644_473_600).saturating_mul(10_000_000);
    let ft = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let mut utc = SYSTEMTIME::default();
        let mut loc = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_ok()
        {
            let loc_days = civil_days(loc.wYear as i32, loc.wMonth as u32, loc.wDay as u32);
            let loc_unix = loc_days
                .saturating_mul(86_400)
                .saturating_add(loc.wHour as i64 * 3600)
                .saturating_add(loc.wMinute as i64 * 60)
                .saturating_add(loc.wSecond as i64);
            Some(loc_unix - unix_secs as i64)
        } else {
            None
        }
    }
}

#[inline]
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    (yr as i32, m as u32, d as u32)
}

pub fn format_local_date_parts(unix_secs: u64) -> (u16, u16, u16, u16, u16, u16) {
    use std::cell::RefCell;
    use windows::Win32::Foundation::SYSTEMTIME;
    if unix_secs == 0 {
        unsafe {
            let loc = GetLocalTime();
            return (loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute, loc.wSecond);
        }
    }

    struct TzCache {
        refreshed: std::time::Instant,
        slots: [(u64, i64); 128],
    }
    thread_local! {
        static TZ_CACHE: RefCell<TzCache> = RefCell::new(TzCache {
            refreshed: std::time::Instant::now(),
            slots: [(u64::MAX, i64::MIN); 128],
        });
    }

    let bucket = unix_secs / 1800;
    let slot_idx = (bucket as usize) & 127;
    let cached_off = TZ_CACHE.with(|cell| {
        let mut c = cell.borrow_mut();
        if c.refreshed.elapsed() > std::time::Duration::from_secs(60) {
            c.slots.fill((u64::MAX, i64::MIN));
            c.refreshed = std::time::Instant::now();
        }
        let (b, off) = c.slots[slot_idx];
        if b == bucket {
            return Some(off);
        }
        let b_start = bucket.saturating_mul(1800);
        let b_end = b_start.saturating_add(1799);
        if let (Some(o1), Some(o2)) = (win32_local_offset_secs(b_start), win32_local_offset_secs(b_end)) {
            let val = if o1 == o2 { o1 } else { i64::MIN + 1 };
            c.slots[slot_idx] = (bucket, val);
            Some(val)
        } else {
            None
        }
    });

    if let Some(off) = cached_off {
        if off > i64::MIN + 1 {
            let loc_unix = (unix_secs as i64).saturating_add(off);
            let days = loc_unix.div_euclid(86_400);
            let rem = loc_unix.rem_euclid(86_400) as u32;
            let (yy, mm, dd) = civil_from_days(days);
            let hh = (rem / 3600) as u16;
            let min = ((rem % 3600) / 60) as u16;
            let sec = (rem % 60) as u16;
            return (yy.clamp(1601, 30000) as u16, mm as u16, dd as u16, hh, min, sec);
        }
    }

    unsafe {
        let ticks = unix_secs.saturating_add(11_644_473_600).saturating_mul(10_000_000);
        let ft = FILETIME {
            dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut utc = SYSTEMTIME::default();
        let mut loc = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_ok()
        {
            (loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute, loc.wSecond)
        } else {
            let g = GetLocalTime();
            (g.wYear, g.wMonth, g.wDay, g.wHour, g.wMinute, g.wSecond)
        }
    }
}

pub(crate) fn civil_days(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn format_relative_time_with_day(unix_secs: u64, now_secs: u64, now_day: i64) -> String {
    if unix_secs == 0 {
        return String::new();
    }
    let diff = now_secs.saturating_sub(unix_secs);
    let (iy, im, id, _, _, _) = format_local_date_parts(unix_secs);
    let day_diff = now_day - civil_days(iy as i32, im as u32, id as u32);

    if day_diff <= 0 {
        if diff < 60 {
            "Just now".into()
        } else if diff < 3600 {
            let m = diff / 60;
            if m == 1 { "1 min ago".into() } else { format!("{m} mins ago") }
        } else {
            let h = diff / 3600;
            if h == 1 { "1 hour ago".into() } else { format!("{h} hours ago") }
        }
    } else if day_diff == 1 {
        "Yesterday".into()
    } else if day_diff < 7 {
        format!("{day_diff} days ago")
    } else if diff < 30 * 86_400 {
        let w = diff / (7 * 86_400);
        if w == 1 { "1 week ago".into() } else { format!("{w} weeks ago") }
    } else if diff < 365 * 86_400 {
        let mo = diff / (30 * 86_400);
        if mo == 1 { "1 month ago".into() } else { format!("{mo} months ago") }
    } else {
        let y = diff / (365 * 86_400);
        if y == 1 { "1 year ago".into() } else { format!("{y} years ago") }
    }
}

pub fn format_relative_time(unix_secs: u64, now_secs: u64) -> String {
    if unix_secs == 0 {
        return String::new();
    }
    let (ny, nm, nd, _, _, _) = format_local_date_parts(now_secs);
    let now_day = civil_days(ny as i32, nm as u32, nd as u32);
    format_relative_time_with_day(unix_secs, now_secs, now_day)
}

pub fn format_exact_date(unix_secs: u64, twenty_four_hour: bool) -> String {
    if unix_secs == 0 {
        return String::new();
    }
    let (yy, mm, dd, hh, min, _) = format_local_date_parts(unix_secs);
    if twenty_four_hour {
        format!("{yy:04}-{mm:02}-{dd:02} {hh:02}:{min:02}")
    } else {
        let (h12, ap) = if hh == 0 {
            (12, "AM")
        } else if hh < 12 {
            (hh, "AM")
        } else if hh == 12 {
            (12, "PM")
        } else {
            (hh - 12, "PM")
        };
        format!("{mm:02}/{dd:02}/{yy:04} {h12}:{min:02} {ap}")
    }
}

pub struct TagStore {
    map: RwLock<HashMap<String, FileTag>>,
    save_lock: parking_lot::Mutex<()>,
    db_path: PathBuf,
}

static TAG_SAVE_SEQ: AtomicU64 = AtomicU64::new(1);

impl TagStore {
    pub fn load() -> Arc<Self> {
        let db_path = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Velum")
            .join("tags.tsv");
        let mut map = HashMap::new();
        if let Ok(content) = std::fs::read_to_string(&db_path) {
            for line in content.lines() {
                if let Some((path, tag_name)) = line.split_once('\t') {
                    if let Some(tag) = FileTag::from_name(tag_name) {
                        map.insert(path.to_ascii_lowercase(), tag);
                    }
                }
            }
        }
        Arc::new(Self {
            map: RwLock::new(map),
            save_lock: parking_lot::Mutex::new(()),
            db_path,
        })
    }

    pub fn get(&self, path: &Path) -> Option<FileTag> {
        let guard = self.map.read();
        if guard.is_empty() {
            return None;
        }
        let key = path.to_string_lossy().to_ascii_lowercase();
        guard.get(&key).copied()
    }

    pub fn set(&self, path: &Path, tag: Option<FileTag>) {
        let key = path.to_string_lossy().to_ascii_lowercase();
        {
            let mut w = self.map.write();
            match tag {
                Some(t) => {
                    w.insert(key, t);
                }
                None => {
                    w.remove(&key);
                }
            }
        }
        let ads = format!("{}:velum.tag", path.to_string_lossy());
        match tag {
            Some(t) => {
                let _ = std::fs::write(&ads, t.name().as_bytes());
            }
            None => {
                let _ = std::fs::remove_file(&ads);
            }
        }
        self.save_db();
    }

    pub fn tagged_paths(&self, tag: FileTag) -> Vec<PathBuf> {
        self.map
            .read()
            .iter()
            .filter_map(|(k, &v)| if v == tag { Some(PathBuf::from(k)) } else { None })
            .collect()
    }

    fn save_db(&self) {
        let _save_guard = self.save_lock.lock();
        if let Some(parent) = self.db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let guard = self.map.read();
        let mut out = String::new();
        for (k, v) in guard.iter() {
            out.push_str(k);
            out.push('\t');
            out.push_str(v.name());
            out.push('\n');
        }
        drop(guard);
        let seq = TAG_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_os = self.db_path.as_os_str().to_os_string();
        tmp_os.push(format!(".{}.{seq}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp_os);
        let ok = (|| -> std::io::Result<()> {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(out.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &self.db_path)?;
            Ok(())
        })();
        if ok.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

pub fn scan_directory_raw(dir: &Path, show_hidden: bool) -> Vec<FileEntry> {
    scan_directory_raw_opts(dir, show_hidden, false)
}

pub fn scan_directory_raw_opts(dir: &Path, show_hidden: bool, show_system_files: bool) -> Vec<FileEntry> {
    scan_directory_raw_opts_cancel(dir, show_hidden, show_system_files, None).unwrap_or_default()
}

pub fn scan_directory_raw_opts_cancel(
    dir: &Path,
    show_hidden: bool,
    show_system_files: bool,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<Vec<FileEntry>> {
    use std::os::windows::ffi::OsStrExt;
    let mut entries = Vec::with_capacity(256);
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    if !matches!(wide.last().copied(), Some(92) | Some(47)) {
        wide.push(b'\\' as u16);
    }
    wide.push(b'*' as u16);
    wide.push(0);
    let now = search::now_unix_secs();
    let (ny, nm, nd, _, _, _) = format_local_date_parts(now);
    let now_day = civil_days(ny as i32, nm as u32, nd as u32);
    let mut seen_steps = 0u32;

    unsafe {
        let mut data = WIN32_FIND_DATAW::default();
        let handle = FindFirstFileExW(
            PCWSTR(wide.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        );
        let Ok(handle) = handle else {
            return Some(entries);
        };
        if handle == INVALID_HANDLE_VALUE {
            return Some(entries);
        }

        loop {
            seen_steps = seen_steps.wrapping_add(1);
            if (seen_steps & 511) == 0 {
                if let Some((gen_atom, gen_id)) = cancel {
                    if gen_atom.load(Ordering::Relaxed) != gen_id {
                        let _ = FindClose(handle);
                        return None;
                    }
                }
            }
            let end = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
            let name_u16 = &data.cFileName[..end];
            let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                || (name_u16.len() == 2 && name_u16[0] == b'.' as u16 && name_u16[1] == b'.' as u16);
            if !is_dot {
                let attrs = data.dwFileAttributes;
                let has_hidden = (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0;
                let has_system = (attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0;
                let is_hidden = has_hidden || has_system;
                let visible = (!has_system || show_system_files) && (!has_hidden || show_hidden);
                if visible {
                    let name = String::from_utf16_lossy(name_u16);
                    let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                    let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
                    let size = if is_dir {
                        0
                    } else {
                        ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64)
                    };
                    let modified_unix = filetime_to_unix(data.ftLastWriteTime);
                    let ext = if is_dir {
                        String::new()
                    } else if let Some(dot) = name.as_bytes().iter().rposition(|&b| b == b'.') {
                        if dot + 1 < name.len() {
                            name[dot + 1..].to_ascii_lowercase()
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    };
                    let kind = if is_dir {
                        FileKind::Folder
                    } else {
                        classify_ext_lower(&ext)
                    };
                    let full_path = dir.join(&name);
                    entries.push(FileEntry {
                        display_rel: name.clone(),
                        name,
                        path: full_path,
                        is_dir,
                        is_hidden,
                        is_reparse,
                        size,
                        modified_unix,
                        modified_label: format_relative_time_with_day(modified_unix, now, now_day),
                        size_label: if is_dir { String::new() } else { format_size(size) },
                        kind,
                        ext,
                        tag: None,
                        cloud_state: CloudSyncState::from_attrs(attrs),
                    });
                }
            }
            if FindNextFileW(handle, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
    }
    Some(entries)
}

pub fn scan_directory_with_tags(dir: &Path, show_hidden: bool, show_system_files: bool, tags: &TagStore) -> Vec<FileEntry> {
    scan_directory_with_tags_cancel(dir, show_hidden, show_system_files, tags, None).unwrap_or_default()
}

pub fn scan_directory_with_tags_cancel(
    dir: &Path,
    show_hidden: bool,
    show_system_files: bool,
    tags: &TagStore,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<Vec<FileEntry>> {
    if dir.to_string_lossy().starts_with("::") {
        return Some(scan_mtp_dir(dir).unwrap_or_default());
    }
    let mut entries = scan_directory_raw_opts_cancel(dir, show_hidden, show_system_files, cancel)?;
    let guard = tags.map.read();
    if !guard.is_empty() {
        let mut key_buf = String::with_capacity(260);
        for e in &mut entries {
            key_buf.clear();
            let s = e.path.to_string_lossy();
            for ch in s.chars() {
                key_buf.push(ch.to_ascii_lowercase());
            }
            e.tag = guard.get(key_buf.as_str()).copied();
        }
    }
    Some(entries)
}

#[derive(Clone, Debug)]
pub enum QuickPreviewData {
    Text {
        path: PathBuf,
        lines: Vec<String>,
        total_bytes: u64,
        truncated: bool,
    },
    Image {
        path: PathBuf,
        size_bytes: u64,
        decoded: Option<Arc<(u32, u32, Vec<u8>)>>,
    },
    Svg {
        path: PathBuf,
        size_bytes: u64,
        svg_bytes: Vec<u8>,
    },
    AnimatedGif {
        path: PathBuf,
        size_bytes: u64,
        frames: Vec<crate::gfx::DecodedGifFrame>,
        width: u32,
        height: u32,
    },
    Font {
        path: PathBuf,
        size_bytes: u64,
        font_bytes: Vec<u8>,
        font_label: String,
    },
    Hex {
        path: PathBuf,
        size_bytes: u64,
        kind: FileKind,
        bytes: Vec<u8>,
    },
    Media {
        path: PathBuf,
        size_bytes: u64,
        kind: FileKind,
        duration_ms: Option<u64>,
        width: Option<u32>,
        height: Option<u32>,
        bitrate_bps: Option<u32>,
    },
    Pdf {
        path: PathBuf,
        page_count: u32,
        preview_limit: u32,
        page_aspects: Vec<f32>,
    },
    Archive {
        path: PathBuf,
        entries: Vec<hash::ZipEntryInfo>,
        total_bytes: u64,
    },
    Folder {
        path: PathBuf,
        item_count: usize,
        folder_count: usize,
        file_count: usize,
        direct_bytes: u64,
    },
    Binary {
        path: PathBuf,
        size_bytes: u64,
        kind: FileKind,
    },
    CloudOnlineOnly {
        path: PathBuf,
        size_bytes: u64,
        kind: FileKind,
    },
}

#[derive(Clone, Debug)]
pub enum IconPayload {
    Bitmap(isize),
    Icon(isize),
    File(PathBuf),
    Bgra {
        width: u32,
        height: u32,
        pixels: Arc<[u8]>,
    },
}

#[derive(Clone, Debug)]
pub enum IconRequest {
    Path { key: String, path: PathBuf, size_px: i32, is_dir: bool },
    PathIconOnly { key: String, path: PathBuf, size_px: i32, is_dir: bool },
    ShellUri { key: String, uri: String, size_px: i32 },
    Ext { key: String, ext: String, size_px: i32 },
    Folder { key: String, size_px: i32, stuffed: bool },
    DirProbeBatch { paths: Vec<PathBuf> },
    RecycleBin { key: String },
    Stock { key: String, kind: StockKind },
    IconResource { key: String, spec: String },
    PreloadCore,
}

#[derive(Clone, Copy, Debug)]
pub enum StockKind {
    Folder,
    Drive,
    Network,
    OneDrive,
    Recycle,
}

pub enum FsEvent {
    DirLoaded {
        pane_id: usize,
        gen_id: u64,
        dir: PathBuf,
        entries: Vec<FileEntry>,
    },
    ExtractDirLoaded {
        gen_id: u64,
        dir: PathBuf,
        entries: Vec<FileEntry>,
    },
    SearchResults {
        pane_id: usize,
        gen_id: u64,
        query: String,
        entries: Vec<FileEntry>,
        done: bool,
    },
    DirChanged {
        dir: PathBuf,
    },
    FolderDirtyHint {
        children: Vec<PathBuf>,
    },
    PreviewLoaded {
        gen_id: u64,
        data: QuickPreviewData,
    },
    PdfPageLoaded {
        gen_id: u64,
        path: PathBuf,
        page_idx: u32,
        png_bytes: Vec<u8>,
    },
    HashComputed {
        path: PathBuf,
        sha256: String,
    },
    MultiHashComputed {
        gen_id: u64,
        path: PathBuf,
        digest: hash::MultiHashDigest,
    },
    NetworkConnectResult {
        req_id: u64,
        unc: String,
        result: Result<Option<PathBuf>, String>,
        auth_required: bool,
    },
    IconReady {
        key: String,
        payload: IconPayload,
    },
    ShellNewReady {
        items: Vec<shell_new::ShellNewItem>,
    },
    PlacesReady {
        cloud_drives: Vec<CloudDriveInfo>,
        mtp_drives: Vec<DriveInfo>,
    },
    DirOccupancy {
        states: Vec<(PathBuf, bool)>,
    },
    FolderSizeBatchReady {
        updates: Vec<(PathBuf, u64, bool, bool)>,
    },
    NetworkLoaded {
        pane_id: usize,
        gen_id: u64,
        container: Option<String>,
        entries: Vec<FileEntry>,
    },
    HomeLoaded {
        pane_id: usize,
        gen_id: u64,
        drives: Vec<DriveInfo>,
        recent: Vec<FileEntry>,
    },
    RecycleBinLoaded {
        pane_id: usize,
        gen_id: u64,
        entries: Vec<FileEntry>,
    },
    OpToast {
        message: String,
        toast_key: Option<String>,
        ok: Option<bool>,
        refresh_dir: Option<PathBuf>,
        select_path: Option<PathBuf>,
        open_dir: Option<PathBuf>,
    },
    DriveEjected {
        path: PathBuf,
        ok: bool,
        message: String,
    },
    ImageMounted {
        pane_id: usize,
        iso_name: String,
        result: Result<Option<PathBuf>, String>,
    },
    ArchiveLoaded {
        pane_id: usize,
        gen_id: u64,
        archive_path: PathBuf,
        result: Result<Vec<archive::ArchiveEntry>, String>,
    },
    ArchiveOpenExtracted {
        result: Result<PathBuf, String>,
    },
    ArchiveClipExtracted {
        archive_path: PathBuf,
        result: Result<Vec<PathBuf>, String>,
    },
    ArchivePreviewReady {
        gen_id: u64,
        virtual_path: PathBuf,
        extracted_path: PathBuf,
        kind: FileKind,
    },
    TransferProgress {
        snapshot: transfer::TransferProgressSnapshot,
    },
    TransferConflict {
        conflict: transfer::TransferConflict,
    },
    TransferFinished {
        result: transfer::TransferResult,
    },
}

#[derive(Clone, Debug)]
pub enum ArchiveExtractAction {
    OpenFile,
    CopyToClipboard,
    PreviewFile {
        gen_id: u64,
        virtual_path: PathBuf,
        kind: FileKind,
    },
    DropToDir {
        dest_dir: PathBuf,
    },
    DropOpenWith {
        app_path: PathBuf,
        label: String,
    },
}

pub enum FsCommand {
    LoadDir {
        pane_id: usize,
        gen_id: u64,
        dir: PathBuf,
        show_hidden: bool,
        show_system_files: bool,
    },
    LoadExtractDir {
        gen_id: u64,
        dir: PathBuf,
        show_hidden: bool,
    },
    Search {
        pane_id: usize,
        gen_id: u64,
        roots: Vec<PathBuf>,
        raw_query: String,
        regex_mode: bool,
    },
    WatchDir {
        dir: PathBuf,
    },
    LoadPreview {
        gen_id: u64,
        path: PathBuf,
        is_dir: bool,
        kind: FileKind,
    },
    ReadHexPreview {
        gen_id: u64,
        path: PathBuf,
    },
    ComputeHash {
        path: PathBuf,
    },
    ComputeMultiHash {
        gen_id: u64,
        path: PathBuf,
    },
    HydrateCloudFile {
        path: PathBuf,
    },
    EjectDrive {
        path: PathBuf,
    },
    LoadNetwork {
        pane_id: usize,
        gen_id: u64,
        container: Option<String>,
    },
    ConnectNetwork {
        unc: String,
        drive_letter: Option<String>,
        username: Option<String>,
        password: Option<String>,
    },
    LoadHome {
        pane_id: usize,
        gen_id: u64,
        places: KnownPlaces,
    },
    RefreshPlaces {
        home: PathBuf,
        drives: Vec<DriveInfo>,
    },
    LoadRecycleBin {
        pane_id: usize,
        gen_id: u64,
    },
    RestoreRecycle {
        paths: Option<Vec<PathBuf>>,
    },
    LoadIcon {
        path: PathBuf,
        size_px: i32,
    },
    LoadArchive {
        pane_id: usize,
        gen_id: u64,
        archive_path: PathBuf,
    },
    ExtractArchiveItems {
        archive_path: PathBuf,
        inner_paths: Vec<String>,
        dest_dir: PathBuf,
        action: ArchiveExtractAction,
    },
    SmartExtract {
        archive: PathBuf,
        mode: archive::ExtractMode,
        custom_dest: Option<PathBuf>,
        open_after: bool,
        overwrite: bool,
    },
    CompressZip {
        paths: Vec<PathBuf>,
        dest_zip: PathBuf,
    },
    MountImage {
        pane_id: usize,
        path: PathBuf,
    },
}

enum PdfCommand {
    OpenDoc { gen_id: u64, path: PathBuf },
    RenderPage { gen_id: u64, path: PathBuf, page_idx: u32 },
}

enum FolderSizeCmd {
    Replace { gen_id: u64, folders: Vec<PathBuf> },
    Append { gen_id: u64, folders: Vec<PathBuf> },
    Cloud { gen_id: u64, folders: Vec<PathBuf> },
}

struct PreviewReq {
    gen_id: u64,
    path: PathBuf,
    is_dir: bool,
    kind: FileKind,
}

struct SearchRequest {
    pane_id: usize,
    gen_id: u64,
    roots: Vec<PathBuf>,
    raw_query: String,
    regex_mode: bool,
}

#[derive(Default)]
struct PendingIndexDeltas {
    upserts: Vec<PathBuf>,
    removals: Vec<PathBuf>,
    dir_snapshots: Vec<(PathBuf, Vec<(String, bool, u64, u64)>)>,
}

struct LazyPdfQueue {
    tx: Sender<PdfCommand>,
    rx: Mutex<Option<Receiver<PdfCommand>>>,
    evt_tx: Sender<FsEvent>,
    preview_gen: Arc<AtomicU64>,
}

impl LazyPdfQueue {
    fn send(&self, cmd: PdfCommand) {
        if let Some(pdf_rx) = self.rx.lock().take() {
            let evt_tx = self.evt_tx.clone();
            let preview_gen = self.preview_gen.clone();
            thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::WinRT::RoInitialize(
                        windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
                    );
                }
                let mut cached: Option<(PathBuf, windows::Data::Pdf::PdfDocument)> = None;
                while let Ok(cmd) = pdf_rx.recv() {
                    match cmd {
                        PdfCommand::OpenDoc { gen_id, path } => {
                            if preview_gen.load(Ordering::Relaxed) != gen_id {
                                continue;
                            }
                            if file_cloud_state(&path) == CloudSyncState::OnlineOnly {
                                let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                                let _ = evt_tx.send(FsEvent::PreviewLoaded {
                                    gen_id,
                                    data: QuickPreviewData::CloudOnlineOnly {
                                        path,
                                        size_bytes,
                                        kind: FileKind::Pdf,
                                    },
                                });
                                post_wake();
                                continue;
                            }
                            if let Some((doc, page_count, preview_limit, page_aspects)) = open_pdf_doc_winrt(&path) {
                                if preview_gen.load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let _ = evt_tx.send(FsEvent::PreviewLoaded {
                                    gen_id,
                                    data: QuickPreviewData::Pdf {
                                        path: path.clone(),
                                        page_count,
                                        preview_limit,
                                        page_aspects,
                                    },
                                });
                                post_wake();

                                for idx in 0..preview_limit.min(2) {
                                    if preview_gen.load(Ordering::Relaxed) != gen_id {
                                        break;
                                    }
                                    if let Some(png_bytes) = render_pdf_doc_page(&doc, idx) {
                                        let _ = evt_tx.send(FsEvent::PdfPageLoaded {
                                            gen_id,
                                            path: path.clone(),
                                            page_idx: idx,
                                            png_bytes,
                                        });
                                        post_wake();
                                    }
                                }
                                cached = Some((path, doc));
                            } else if preview_gen.load(Ordering::Relaxed) == gen_id {
                                cached = None;
                                let _ = evt_tx.send(FsEvent::PreviewLoaded {
                                    gen_id,
                                    data: QuickPreviewData::Pdf {
                                        path,
                                        page_count: 0,
                                        preview_limit: 0,
                                        page_aspects: Vec::new(),
                                    },
                                });
                                post_wake();
                            }
                        }
                        PdfCommand::RenderPage { gen_id, path, page_idx } => {
                            if preview_gen.load(Ordering::Relaxed) != gen_id {
                                continue;
                            }
                            let needs_open = cached.as_ref().map(|(p, _)| p != &path).unwrap_or(true);
                            if needs_open {
                                cached = open_pdf_doc_winrt(&path).map(|(d, _, _, _)| (path.clone(), d));
                            }
                            if let Some((ref cp, ref doc)) = cached {
                                if cp == &path {
                                    if let Some(png_bytes) = render_pdf_doc_page(doc, page_idx) {
                                        if preview_gen.load(Ordering::Relaxed) == gen_id {
                                            let _ = evt_tx.send(FsEvent::PdfPageLoaded {
                                                gen_id,
                                                path,
                                                page_idx,
                                                png_bytes,
                                            });
                                            post_wake();
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                drop(cached);
                unsafe {
                    windows::Win32::System::WinRT::RoUninitialize();
                }
            });
        }
        let _ = self.tx.send(cmd);
    }
}

struct LazyHashQueue {
    tx: Sender<PathBuf>,
    rx: Mutex<Option<Receiver<PathBuf>>>,
    evt_tx: Sender<FsEvent>,
}

impl LazyHashQueue {
    fn send(&self, path: PathBuf) {
        if let Some(hash_rx) = self.rx.lock().take() {
            let evt_tx = self.evt_tx.clone();
            thread::spawn(move || {
                while let Ok(path) = hash_rx.recv() {
                    if let Ok(sha256) = hash::sha256_file(&path) {
                        let _ = evt_tx.send(FsEvent::HashComputed { path, sha256 });
                        post_wake();
                    }
                }
            });
        }
        let _ = self.tx.send(path);
    }
}

pub struct FsEngine {
    pub tx: Sender<FsCommand>,
    pub rx: Receiver<FsEvent>,
    pub tags: Arc<TagStore>,
    pub scan_gen: Arc<[AtomicU64; 2]>,
    pub extract_gen: Arc<AtomicU64>,
    pub search_gen: Arc<AtomicU64>,
    pub preview_gen: Arc<AtomicU64>,
    pub folder_size_gen: Arc<AtomicU64>,
    pub cloud_size_gen: Arc<AtomicU64>,
    evt_tx: Sender<FsEvent>,
    watch_tx: Sender<PathBuf>,
    watch_wake: isize,
    fast_icon_tx: Sender<IconRequest>,
    slow_icon_tx: Sender<IconRequest>,
    thumb_queue: Arc<(Mutex<(u64, VecDeque<(u64, IconRequest)>)>, Condvar)>,
    thumb_shutdown: Arc<AtomicBool>,
    probe_tx: Sender<IconRequest>,
    folder_size_tx: Sender<FolderSizeCmd>,
    preview_tx: Sender<PreviewReq>,
    pdf_queue: Arc<LazyPdfQueue>,
    hash_queue: Arc<LazyHashQueue>,
    search_tx: Sender<SearchRequest>,
    transfer_tx: Sender<transfer::TransferRequest>,
    transfer_gen: Arc<AtomicU64>,
    index_dirty: Arc<AtomicBool>,
    index_enabled: Arc<AtomicBool>,
    index_cancel: Arc<AtomicBool>,
    index_wake_tx: Sender<()>,
}

impl Drop for FsEngine {
    fn drop(&mut self) {
        self.index_cancel.store(true, Ordering::Relaxed);
        self.search_gen.fetch_add(1, Ordering::Relaxed);
        self.thumb_shutdown.store(true, Ordering::Release);
        self.thumb_queue.1.notify_all();
        if self.watch_wake != 0 {
            unsafe {
                let h = windows::Win32::Foundation::HANDLE(self.watch_wake as *mut _);
                let _ = SetEvent(h);
            }
        }
    }
}

impl FsEngine {
    pub fn start() -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<FsCommand>();
        let (evt_tx, evt_rx) = unbounded::<FsEvent>();
        let (watch_tx, watch_rx) = unbounded::<PathBuf>();
        let (fast_icon_tx, fast_icon_rx) = unbounded::<IconRequest>();
        let (slow_icon_tx, slow_icon_rx) = unbounded::<IconRequest>();
        let thumb_queue = Arc::new((
            Mutex::new((0u64, VecDeque::<(u64, IconRequest)>::new())),
            Condvar::new(),
        ));
        let thumb_shutdown = Arc::new(AtomicBool::new(false));
        let (probe_tx, probe_rx) = unbounded::<IconRequest>();
        let (fsize_tx, fsize_rx) = unbounded::<FolderSizeCmd>();
        let (preview_tx, preview_rx) = unbounded::<PreviewReq>();
        let watch_wake = unsafe {
            CreateEventW(None, true, false, None)
                .map(|h| h.0 as isize)
                .unwrap_or(0)
        };
        let (pdf_tx, pdf_rx) = unbounded::<PdfCommand>();
        let (hash_tx, hash_rx) = unbounded::<PathBuf>();
        let (search_tx, search_rx) = unbounded::<SearchRequest>();
        let (transfer_tx, transfer_rx) = unbounded::<transfer::TransferRequest>();
        let (index_wake_tx, index_wake_rx) = bounded::<()>(1);

        let tags = TagStore::load();
        {
            let evt_tx = evt_tx.clone();
            thread::spawn(move || {
                thread::sleep(std::time::Duration::from_millis(180));
                let items = shell_new::discover_shell_new_items();
                let _ = evt_tx.send(FsEvent::ShellNewReady { items });
                post_wake();
            });
        }
        let scan_gen = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let extract_gen = Arc::new(AtomicU64::new(0));
        let search_gen = Arc::new(AtomicU64::new(0));
        let preview_gen = Arc::new(AtomicU64::new(0));
        let folder_size_gen = Arc::new(AtomicU64::new(0));
        let cloud_size_gen = Arc::new(AtomicU64::new(0));
        let transfer_gen = Arc::new(AtomicU64::new(0));
        let pdf_queue = Arc::new(LazyPdfQueue {
            tx: pdf_tx,
            rx: Mutex::new(Some(pdf_rx)),
            evt_tx: evt_tx.clone(),
            preview_gen: preview_gen.clone(),
        });
        let hash_queue = Arc::new(LazyHashQueue {
            tx: hash_tx,
            rx: Mutex::new(Some(hash_rx)),
            evt_tx: evt_tx.clone(),
        });
        let pc_index: Arc<RwLock<Option<search::PcSearchIndex>>> = Arc::new(RwLock::new(None));
        let index_dirty = Arc::new(AtomicBool::new(false));
        let index_enabled = Arc::new(AtomicBool::new(false));
        let index_cancel = Arc::new(AtomicBool::new(false));
        let index_deltas = Arc::new(Mutex::new(PendingIndexDeltas::default()));

        {
            let pc_index = pc_index.clone();
            let index_dirty = index_dirty.clone();
            let index_enabled = index_enabled.clone();
            let index_cancel = index_cancel.clone();
            let index_deltas = index_deltas.clone();
            thread::spawn(move || {
                thread::sleep(std::time::Duration::from_millis(400));
                archive::cleanup_stale_archive_temp();
                let drive_roots = || -> Vec<PathBuf> {
                    enumerate_drives()
                        .into_iter()
                        .filter(|d| matches!(d.kind, DriveKind::Fixed | DriveKind::RamDisk))
                        .map(|d| d.path)
                        .collect()
                };
                let mut built_once = false;
                let mut last_build = std::time::Instant::now();
                let mut usn_cursors: HashMap<char, (u64, i64)> = HashMap::new();
                loop {
                    if index_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let timeout = if index_enabled.load(Ordering::Relaxed) {
                        std::time::Duration::from_secs(90)
                    } else {
                        std::time::Duration::from_secs(3600)
                    };
                    match index_wake_rx.recv_timeout(timeout) {
                        Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                    }
                    while index_wake_rx.try_recv().is_ok() {}
                    if index_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if !index_enabled.load(Ordering::Relaxed) {
                        continue;
                    }

                    if built_once {
                        let deltas = {
                            let mut g = index_deltas.lock();
                            std::mem::take(&mut *g)
                        };
                        let mut usn_updated: Vec<PathBuf> = Vec::new();
                        let mut usn_deleted: Vec<PathBuf> = Vec::new();
                        let mut usn_broken = false;
                        for (&drv, cursor) in usn_cursors.iter_mut() {
                            match search::PcSearchIndex::read_usn_journal_deltas(drv, cursor.0, cursor.1) {
                                Some((next_usn, upd, del)) => {
                                    cursor.1 = next_usn;
                                    usn_updated.extend(upd);
                                    usn_deleted.extend(del);
                                }
                                None => {
                                    usn_broken = true;
                                }
                            }
                        }

                        let total_delta_items = deltas.upserts.len()
                            + deltas.removals.len()
                            + usn_updated.len()
                            + usn_deleted.len();

                        if total_delta_items > 10_000 {
                            index_dirty.store(true, Ordering::Relaxed);
                        } else if !deltas.dir_snapshots.is_empty()
                            || !deltas.upserts.is_empty()
                            || !deltas.removals.is_empty()
                            || !usn_updated.is_empty()
                            || !usn_deleted.is_empty()
                        {
                            let mut all_removals = deltas.removals;
                            all_removals.extend(usn_deleted);
                            let mut to_upsert: Vec<(PathBuf, bool, u64, u64)> = Vec::new();
                            for p in deltas.upserts.into_iter().chain(usn_updated) {
                                match std::fs::symlink_metadata(&p) {
                                    Ok(meta) => {
                                        let is_dir = meta.is_dir();
                                        let size = if is_dir { 0 } else { meta.len() };
                                        let mtime = meta
                                            .modified()
                                            .ok()
                                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                            .map(|d| d.as_secs())
                                            .unwrap_or(0);
                                        to_upsert.push((p, is_dir, size, mtime));
                                    }
                                    Err(_) => {
                                        all_removals.push(p);
                                    }
                                }
                            }
                            let mut idx_guard = pc_index.write();
                            if let Some(ref mut idx) = *idx_guard {
                                for (dir, entries) in deltas.dir_snapshots {
                                    idx.insert_or_replace_dir_entries(&dir, &entries);
                                }
                                if !all_removals.is_empty() {
                                    idx.remove_paths(&all_removals);
                                }
                                for (p, is_dir, size, mtime) in to_upsert {
                                    idx.upsert_path(&p, is_dir, size, mtime);
                                }
                            }
                        }

                        if !index_dirty.load(Ordering::Relaxed) {
                            continue;
                        }
                        if !usn_broken && !usn_cursors.is_empty() {
                            index_dirty.store(false, Ordering::Relaxed);
                            continue;
                        }
                        let since = last_build.elapsed();
                        if since < std::time::Duration::from_secs(300) {
                            continue;
                        }
                    }

                    index_dirty.store(false, Ordering::Relaxed);
                    let roots = drive_roots();
                    usn_cursors.clear();
                    for r in &roots {
                        if let Some(ch) = r
                            .to_string_lossy()
                            .chars()
                            .next()
                            .filter(|c| c.is_ascii_alphabetic())
                        {
                            if let Some(cur) = search::PcSearchIndex::query_usn_journal_cursor(ch) {
                                usn_cursors.insert(ch.to_ascii_uppercase(), cur);
                            }
                        }
                    }
                    if let Some(full) = search::PcSearchIndex::build(&roots, true, &index_cancel) {
                        *pc_index.write() = Some(full);
                    }
                    built_once = true;
                    last_build = std::time::Instant::now();
                }
            });
        }

        {
            let evt_tx = evt_tx.clone();
            let tags = tags.clone();
            let search_gen = search_gen.clone();
            let pc_index = pc_index.clone();
            thread::spawn(move || {
                while let Some(req) =
                    search::recv_debounced(&search_rx, std::time::Duration::from_millis(55))
                {
                    if search_gen.load(Ordering::Relaxed) != req.gen_id {
                        continue;
                    }
                    let parsed = search::parse_query_with_opts(&req.raw_query, req.regex_mode);
                    let search_roots = if let Some(ref scope) = parsed.scope_dir {
                        vec![scope.clone()]
                    } else {
                        req.roots.clone()
                    };
                    let is_pc_scope = search::is_pc_search_roots(&search_roots);
                    let multi_root = search_roots.len() > 1;
                    let max_results = if is_pc_scope { 400 } else { 200 };
                    let mut seeded_hits: Vec<FileEntry> = Vec::new();
                    let tags_empty = tags.map.read().is_empty();

                    if parsed.contains.is_none() && parsed.tag_filter.is_none() {
                        let idx_guard = pc_index.read();
                        if let Some(ref idx) = *idx_guard {
                            let idx_is_complete = idx.complete;
                            let mut idx_hits = idx.query(
                                &search_roots,
                                multi_root,
                                &parsed,
                                max_results,
                                req.gen_id,
                                &search_gen,
                            );
                            drop(idx_guard);
                            if search_gen.load(Ordering::Relaxed) != req.gen_id {
                                continue;
                            }
                            if !idx_hits.is_empty() {
                                if !tags_empty {
                                    for e in &mut idx_hits {
                                        e.tag = tags.get(&e.path);
                                    }
                                }
                                seeded_hits = idx_hits;
                                let _ = evt_tx.send(FsEvent::SearchResults {
                                    pane_id: req.pane_id,
                                    gen_id: req.gen_id,
                                    query: req.raw_query.clone(),
                                    entries: seeded_hits.clone(),
                                    done: is_pc_scope && idx_is_complete,
                                });
                                post_wake();
                                if is_pc_scope && idx_is_complete {
                                    continue;
                                }
                            }
                        }
                    }

                    if search_gen.load(Ordering::Relaxed) != req.gen_id {
                        continue;
                    }

                    let mut entries = search::recursive_search_roots_scoped(
                        &search_roots,
                        is_pc_scope,
                        &parsed,
                        req.gen_id,
                        &search_gen,
                        max_results,
                        |delta| {
                            if search_gen.load(Ordering::Relaxed) == req.gen_id {
                                let mut tagged = delta.to_vec();
                                if !tags_empty {
                                    for e in &mut tagged {
                                        e.tag = tags.get(&e.path);
                                    }
                                }
                                seeded_hits = search::merge_search_results(
                                    &seeded_hits,
                                    &tagged,
                                    max_results,
                                );
                                let _ = evt_tx.send(FsEvent::SearchResults {
                                    pane_id: req.pane_id,
                                    gen_id: req.gen_id,
                                    query: req.raw_query.clone(),
                                    entries: seeded_hits.clone(),
                                    done: false,
                                });
                                post_wake();
                            }
                        },
                    );
                    if !tags_empty {
                        for e in &mut entries {
                            e.tag = tags.get(&e.path);
                        }
                    }
                    if search_gen.load(Ordering::Relaxed) == req.gen_id {
                        if !seeded_hits.is_empty() && !is_pc_scope {
                            seeded_hits.retain(|e| e.path.exists());
                        }
                        let merged =
                            search::merge_search_results(&seeded_hits, &entries, max_results);
                        let _ = evt_tx.send(FsEvent::SearchResults {
                            pane_id: req.pane_id,
                            gen_id: req.gen_id,
                            query: req.raw_query,
                            entries: merged,
                            done: true,
                        });
                        post_wake();
                    }
                }
            });
        }

        {
            let evt_tx = evt_tx.clone();
            let tags = tags.clone();
            let scan_gen = scan_gen.clone();
            let extract_gen = extract_gen.clone();
            let preview_gen = preview_gen.clone();
            let (slow_tx, slow_rx) = unbounded::<FsCommand>();
            let hash_q = hash_queue.clone();
            let pdf_q = pdf_queue.clone();
            let index_deltas_cmd = index_deltas.clone();
            let index_enabled_cmd = index_enabled.clone();
            let index_wake_cmd = index_wake_tx.clone();
            {
                let evt_tx = evt_tx.clone();
                let tags = tags.clone();
                let scan_gen = scan_gen.clone();
                let preview_gen = preview_gen.clone();
                thread::spawn(move || {
                    let _com = init_sta();
                    while let Ok(cmd) = slow_rx.recv() {
                        match cmd {
                            FsCommand::LoadDir {
                                pane_id,
                                gen_id,
                                dir,
                                ..
                            } => {
                                let pane_slot = pane_id.min(1);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let entries = match scan_mtp_dir(&dir) {
                                    Ok(list) => list,
                                    Err(err) => {
                                        let _ = evt_tx.send(FsEvent::OpToast {
                                            message: err,
                                            toast_key: None,
                                            ok: Some(false),
                                            refresh_dir: None,
                                            select_path: None,
                                            open_dir: None,
                                        });
                                        Vec::new()
                                    }
                                };
                                if scan_gen[pane_slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FsEvent::DirLoaded {
                                        pane_id,
                                        gen_id,
                                        dir,
                                        entries,
                                    });
                                    post_wake();
                                }
                            }
                            FsCommand::ConnectNetwork {
                                unc,
                                drive_letter,
                                username,
                                password,
                            } => {
                                let result = connect_network_share_impl(
                                    &unc,
                                    drive_letter.as_deref(),
                                    username.as_deref(),
                                    password.as_deref(),
                                );
                                let auth_required = result
                                    .as_ref()
                                    .is_err_and(|e| e.starts_with("SMB_AUTH_REQUIRED:"));
                                let _ = evt_tx.send(FsEvent::NetworkConnectResult {
                                    req_id: 0,
                                    unc,
                                    result,
                                    auth_required,
                                });
                                post_wake();
                            }
                            FsCommand::RestoreRecycle { paths } => {
                                let res = match paths {
                                    Some(ref list) => ops::restore_recycled_paths(list),
                                    None => ops::restore_all_recycle_items(),
                                };
                                let (message, ok) = match res {
                                    Ok(n) => (format!("Restored {n} item(s) from Recycle Bin"), true),
                                    Err(e) => (format!("Restore failed: {e}"), false),
                                };
                                let _ = evt_tx.send(FsEvent::OpToast {
                                    message,
                                    toast_key: Some("recycle:restore".to_string()),
                                    ok: Some(ok),
                                    refresh_dir: None,
                                    select_path: None,
                                    open_dir: None,
                                });
                                post_wake();
                            }
                            FsCommand::HydrateCloudFile { path } => {
                                let refresh_dir = path.parent().map(|p| p.to_path_buf());
                                let (message, ok) = match ops::hydrate_cloud_file(&path) {
                                    Ok(()) => (
                                        format!(
                                            "Downloaded {}",
                                            path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
                                        ),
                                        true,
                                    ),
                                    Err(e) => (e, false),
                                };
                                let _ = evt_tx.send(FsEvent::OpToast {
                                    message,
                                    toast_key: None,
                                    ok: Some(ok),
                                    refresh_dir,
                                    select_path: Some(path),
                                    open_dir: None,
                                });
                                post_wake();
                            }
                            FsCommand::LoadNetwork {
                                pane_id,
                                gen_id,
                                container,
                            } => {
                                let pane_slot = pane_id.min(1);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let entries = enumerate_network_resources(container.as_deref());
                                if scan_gen[pane_slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FsEvent::NetworkLoaded {
                                        pane_id,
                                        gen_id,
                                        container,
                                        entries,
                                    });
                                    post_wake();
                                }
                            }
                            FsCommand::RefreshPlaces { home, drives } => {
                                let (cloud_drives, mtp_raw) = std::thread::scope(|s| {
                                    let h1 = s.spawn(|| discover_cloud_drives(&home, &drives));
                                    let h2 = s.spawn(enumerate_mtp_devices);
                                    (
                                        h1.join().unwrap_or_default(),
                                        h2.join().unwrap_or_default(),
                                    )
                                });
                                let mtp_drives: Vec<DriveInfo> = mtp_raw
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, (name, parsing_path))| DriveInfo {
                                        id: format!("mtp-{idx}"),
                                        label: name,
                                        path: PathBuf::from(&parsing_path),
                                        free_bytes: 0,
                                        total_bytes: 0,
                                        kind: DriveKind::Removable,
                                        is_ejectable: false,
                                        fs_name: "MTP".to_string(),
                                    })
                                    .collect();
                                let _ = evt_tx.send(FsEvent::PlacesReady {
                                    cloud_drives,
                                    mtp_drives,
                                });
                                post_wake();
                            }
                            FsCommand::LoadHome {
                                pane_id,
                                gen_id,
                                places,
                            } => {
                                let pane_slot = pane_id.min(1);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let drives = if places.drives.is_empty() {
                                    enumerate_drives()
                                } else {
                                    places.drives.clone()
                                };
                                let recent = scan_recent_files(&places, &tags);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FsEvent::HomeLoaded {
                                        pane_id,
                                        gen_id,
                                        drives,
                                        recent,
                                    });
                                    post_wake();
                                }
                            }
                            FsCommand::LoadRecycleBin { pane_id, gen_id } => {
                                let pane_slot = pane_id.min(1);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let entries = enumerate_recycle_bin();
                                if scan_gen[pane_slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FsEvent::RecycleBinLoaded {
                                        pane_id,
                                        gen_id,
                                        entries,
                                    });
                                    post_wake();
                                }
                            }
                            FsCommand::LoadArchive {
                                pane_id,
                                gen_id,
                                archive_path,
                            } => {
                                let pane_slot = pane_id.min(1);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) != gen_id {
                                    continue;
                                }
                                let result = archive::list_archive_tree(&archive_path);
                                if scan_gen[pane_slot].load(Ordering::Relaxed) == gen_id {
                                    let _ = evt_tx.send(FsEvent::ArchiveLoaded {
                                        pane_id,
                                        gen_id,
                                        archive_path,
                                        result,
                                    });
                                    post_wake();
                                }
                            }
                            FsCommand::ExtractArchiveItems {
                                archive_path,
                                inner_paths,
                                dest_dir,
                                action,
                            } => {
                                if let ArchiveExtractAction::PreviewFile { gen_id, .. } = &action {
                                    if preview_gen.load(Ordering::Relaxed) != *gen_id {
                                        continue;
                                    }
                                }
                                let res = match &action {
                                    ArchiveExtractAction::DropToDir { dest_dir } => {
                                        archive::extract_items_flat_to_dir(&archive_path, &inner_paths, dest_dir)
                                    }
                                    ArchiveExtractAction::DropOpenWith { .. } => {
                                        archive::extract_items_flat_to_dir(&archive_path, &inner_paths, &dest_dir)
                                    }
                                    _ => archive::extract_items_to_dir(&archive_path, &inner_paths, &dest_dir),
                                };
                                match action {
                                    ArchiveExtractAction::OpenFile => {
                                        let single = res.map(|mut v| v.remove(0));
                                        let _ = evt_tx.send(FsEvent::ArchiveOpenExtracted { result: single });
                                        post_wake();
                                    }
                                    ArchiveExtractAction::CopyToClipboard => {
                                        let _ = evt_tx.send(FsEvent::ArchiveClipExtracted {
                                            archive_path,
                                            result: res,
                                        });
                                        post_wake();
                                    }
                                    ArchiveExtractAction::DropToDir { dest_dir } => {
                                        let dest_title = dest_dir
                                            .file_name()
                                            .and_then(|s| s.to_str())
                                            .map(|s| s.to_string())
                                            .unwrap_or_else(|| dest_dir.to_string_lossy().to_string());
                                        let tkey = archive_drop_toast_key(&archive_path);
                                        let (message, ok, select_path) = match res {
                                            Ok(paths) => (
                                                format!("Extracted {} item(s) to {dest_title}", paths.len()),
                                                true,
                                                paths.into_iter().next(),
                                            ),
                                            Err(e) => (format!("Extract failed: {e}"), false, None),
                                        };
                                        let _ = evt_tx.send(FsEvent::OpToast {
                                            message,
                                            toast_key: Some(tkey),
                                            ok: Some(ok),
                                            refresh_dir: Some(dest_dir),
                                            select_path,
                                            open_dir: None,
                                        });
                                        post_wake();
                                    }
                                    ArchiveExtractAction::DropOpenWith { app_path, label } => {
                                        let tkey = archive_drop_toast_key(&archive_path);
                                        let (message, ok) = match res {
                                            Ok(paths) => match ops::open_files_with_app(&app_path, &paths) {
                                                Ok(()) => (format!("Opening {} item(s) with {label}", paths.len()), true),
                                                Err(e) => (e, false),
                                            },
                                            Err(e) => (format!("Extract failed: {e}"), false),
                                        };
                                        let _ = evt_tx.send(FsEvent::OpToast {
                                            message,
                                            toast_key: Some(tkey),
                                            ok: Some(ok),
                                            refresh_dir: None,
                                            select_path: None,
                                            open_dir: None,
                                        });
                                        post_wake();
                                    }
                                    ArchiveExtractAction::PreviewFile {
                                        gen_id,
                                        virtual_path,
                                        kind,
                                    } => {
                                        if preview_gen.load(Ordering::Relaxed) != gen_id {
                                            continue;
                                        }
                                        match res {
                                            Ok(mut paths) => {
                                                if let Some(extracted_path) = paths.pop() {
                                                    let is_pdf = extracted_path
                                                        .extension()
                                                        .and_then(|e| e.to_str())
                                                        .map(|e| e.eq_ignore_ascii_case("pdf"))
                                                        .unwrap_or(false);
                                                    let _ = evt_tx.send(FsEvent::ArchivePreviewReady {
                                                        gen_id,
                                                        virtual_path,
                                                        extracted_path: extracted_path.clone(),
                                                        kind,
                                                    });
                                                    if is_pdf {
                                                        pdf_q.send(PdfCommand::OpenDoc {
                                                            gen_id,
                                                            path: extracted_path,
                                                        });
                                                    } else {
                                                        let data = build_preview(&extracted_path, false, kind);
                                                        let _ = evt_tx.send(FsEvent::PreviewLoaded { gen_id, data });
                                                    }
                                                    post_wake();
                                                } else {
                                                    let _ = evt_tx.send(FsEvent::PreviewLoaded {
                                                        gen_id,
                                                        data: QuickPreviewData::Binary {
                                                            path: virtual_path,
                                                            size_bytes: 0,
                                                            kind,
                                                        },
                                                    });
                                                    post_wake();
                                                }
                                            }
                                            Err(err) => {
                                                let _ = evt_tx.send(FsEvent::PreviewLoaded {
                                                    gen_id,
                                                    data: QuickPreviewData::Text {
                                                        path: virtual_path,
                                                        lines: vec![format!("Preview failed: {err}")],
                                                        total_bytes: 0,
                                                        truncated: false,
                                                    },
                                                });
                                                post_wake();
                                            }
                                        }
                                    }
                                }
                            }
                            FsCommand::SmartExtract { archive, mode, custom_dest, open_after, overwrite } => {
                                let tkey = archive_extract_toast_key(&archive);
                                let refresh_dir = custom_dest
                                    .clone()
                                    .or_else(|| archive.parent().map(|p| p.to_path_buf()));
                                let (message, ok, select_path, open_dir) = match archive::extract_all_with_opts(
                                    &archive,
                                    mode,
                                    custom_dest.as_deref(),
                                    overwrite,
                                ) {
                                    Ok(out_dir) => (
                                        format!(
                                            "Extracted to {}",
                                            out_dir.file_name().and_then(|s| s.to_str()).unwrap_or("folder")
                                        ),
                                        true,
                                        Some(out_dir.clone()),
                                        if open_after { Some(out_dir) } else { None },
                                    ),
                                    Err(e) => (format!("Extract failed: {e}"), false, None, None),
                                };
                                let _ = evt_tx.send(FsEvent::OpToast {
                                    message,
                                    toast_key: Some(tkey),
                                    ok: Some(ok),
                                    refresh_dir,
                                    select_path,
                                    open_dir,
                                });
                                post_wake();
                            }
                            FsCommand::MountImage { pane_id, path } => {
                                let iso_name = path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("image")
                                    .to_string();
                                let result = ops::mount_disk_image(&path);
                                let _ = evt_tx.send(FsEvent::ImageMounted {
                                    pane_id,
                                    iso_name,
                                    result,
                                });
                                post_wake();
                            }
                            FsCommand::CompressZip { paths, dest_zip } => {
                                let tkey = zip_toast_key(&dest_zip);
                                let refresh_dir = dest_zip.parent().map(|p| p.to_path_buf());
                                let name = dest_zip
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("archive.zip")
                                    .to_string();
                                let (message, ok, select_path) = match ops::compress_to_zip(&paths, &dest_zip) {
                                    Ok(()) => (format!("Created {name}"), true, Some(dest_zip)),
                                    Err(e) => (format!("Compress failed: {e}"), false, None),
                                };
                                let _ = evt_tx.send(FsEvent::OpToast {
                                    message,
                                    toast_key: Some(tkey),
                                    ok: Some(ok),
                                    refresh_dir,
                                    select_path,
                                    open_dir: None,
                                });
                                post_wake();
                            }
                            _ => {}
                        }
                    }
                });
            }
            thread::spawn(move || {
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        FsCommand::LoadDir {
                            pane_id,
                            gen_id,
                            dir,
                            show_hidden,
                            show_system_files,
                        } => {
                            let pane_atom = &scan_gen[pane_id.min(1)];
                            if pane_atom.load(Ordering::Relaxed) != gen_id {
                                continue;
                            }
                            if dir.to_string_lossy().starts_with("::") {
                                let _ = slow_tx.send(FsCommand::LoadDir {
                                    pane_id,
                                    gen_id,
                                    dir,
                                    show_hidden,
                                    show_system_files,
                                });
                                continue;
                            }
                            if let Some(entries) = scan_directory_with_tags_cancel(
                                &dir,
                                show_hidden,
                                show_system_files,
                                &tags,
                                Some((pane_atom, gen_id)),
                            ) {
                                if index_enabled_cmd.load(Ordering::Relaxed)
                                    && entries.len() <= 4096
                                {
                                    let snap: Vec<(String, bool, u64, u64)> = entries
                                        .iter()
                                        .map(|e| {
                                            (
                                                e.name.clone(),
                                                e.is_dir,
                                                e.size,
                                                e.modified_unix,
                                            )
                                        })
                                        .collect();
                                    let mut g = index_deltas_cmd.lock();
                                    if g.dir_snapshots.len() < 32 {
                                        g.dir_snapshots.push((dir.clone(), snap));
                                    }
                                    drop(g);
                                    let _ = index_wake_cmd.try_send(());
                                }
                                let _ = evt_tx.send(FsEvent::DirLoaded {
                                    pane_id,
                                    gen_id,
                                    dir,
                                    entries,
                                });
                                post_wake();
                            }
                        }
                        FsCommand::LoadExtractDir {
                            gen_id,
                            dir,
                            show_hidden,
                        } => {
                            if extract_gen.load(Ordering::Relaxed) != gen_id {
                                continue;
                            }
                            let mut entries = scan_directory_raw(&dir, show_hidden);
                            entries.sort_by(|a, b| {
                                b.is_dir.cmp(&a.is_dir).then_with(|| {
                                    let ab = a.name.as_bytes();
                                    let bb = b.name.as_bytes();
                                    for i in 0..ab.len().min(bb.len()) {
                                        let o = ab[i].to_ascii_lowercase().cmp(&bb[i].to_ascii_lowercase());
                                        if o != std::cmp::Ordering::Equal {
                                            return o;
                                        }
                                    }
                                    ab.len().cmp(&bb.len())
                                })
                            });
                            if extract_gen.load(Ordering::Relaxed) == gen_id {
                                let _ = evt_tx.send(FsEvent::ExtractDirLoaded {
                                    gen_id,
                                    dir,
                                    entries,
                                });
                                post_wake();
                            }
                        }
                        FsCommand::Search { .. } | FsCommand::WatchDir { .. } | FsCommand::LoadIcon { .. } => {}
                        FsCommand::LoadPreview {
                            gen_id,
                            path,
                            is_dir,
                            kind,
                        } => {
                            if preview_gen.load(Ordering::Relaxed) != gen_id {
                                continue;
                            }
                            let data = build_preview(&path, is_dir, kind);
                            if preview_gen.load(Ordering::Relaxed) == gen_id {
                                let _ = evt_tx.send(FsEvent::PreviewLoaded { gen_id, data });
                                post_wake();
                            }
                        }
                        FsCommand::ReadHexPreview { gen_id, path } => {
                            let data = read_hex_preview(&path, 8192);
                            let _ = evt_tx.send(FsEvent::PreviewLoaded { gen_id, data });
                            post_wake();
                        }
                        FsCommand::ComputeHash { path } => {
                            hash_q.send(path);
                        }
                        FsCommand::ComputeMultiHash { gen_id, path } => {
                            let evt_tx_bg = evt_tx.clone();
                            thread::spawn(move || {
                                if let Ok(digest) = hash::compute_multi_hash(&path) {
                                    let _ = evt_tx_bg.send(FsEvent::MultiHashComputed {
                                        gen_id,
                                        path,
                                        digest,
                                    });
                                    post_wake();
                                }
                            });
                        }
                        FsCommand::EjectDrive { path } => {
                            let evt_tx_bg = evt_tx.clone();
                            let wake_bg = post_wake.clone();
                            thread::spawn(move || {
                                thread::sleep(std::time::Duration::from_millis(220));
                                let (ok, message) = match ops::eject_drive(&path) {
                                    Ok(msg) => (true, msg),
                                    Err(err) => (false, err),
                                };
                                let _ = evt_tx_bg.send(FsEvent::DriveEjected { path, ok, message });
                                wake_bg();
                            });
                        }
                        other @ (FsCommand::HydrateCloudFile { .. }
                        | FsCommand::LoadNetwork { .. }
                        | FsCommand::ConnectNetwork { .. }
                        | FsCommand::LoadHome { .. }
                        | FsCommand::RefreshPlaces { .. }
                        | FsCommand::LoadRecycleBin { .. }
                        | FsCommand::RestoreRecycle { .. }
                        | FsCommand::LoadArchive { .. }
                        | FsCommand::ExtractArchiveItems { .. }
                        | FsCommand::SmartExtract { .. }
                        | FsCommand::CompressZip { .. }
                        | FsCommand::MountImage { .. }) => {
                            let _ = slow_tx.send(other);
                        }
                    }
                }
            });
        }

        for _ in 0..4 {
            let fast_rx = fast_icon_rx.clone();
            let evt_tx = evt_tx.clone();
            thread::spawn(move || {
                let _com = init_sta();
                while let Ok(req) = fast_rx.recv() {
                    process_icon_request(req, &evt_tx);
                }
                clear_thread_imglists();
            });
        }

        for _ in 0..3 {
            let slow_rx = slow_icon_rx.clone();
            let evt_tx = evt_tx.clone();
            thread::spawn(move || {
                let _com = init_sta();
                while let Ok(req) = slow_rx.recv() {
                    process_icon_request(req, &evt_tx);
                }
                clear_thread_imglists();
            });
        }

        for _ in 0..4 {
            let tq = thumb_queue.clone();
            let shutdown = thumb_shutdown.clone();
            let evt_tx = evt_tx.clone();
            thread::spawn(move || {
                let _com = init_sta();
                loop {
                    let next = {
                        let (ref lock, ref cv) = *tq;
                        let mut guard = lock.lock();
                        loop {
                            if shutdown.load(Ordering::Acquire) {
                                drop(guard);
                                clear_thread_imglists();
                                return;
                            }
                            if let Some((q_gen, req)) = guard.1.pop_front() {
                                if q_gen != guard.0 {
                                    continue;
                                }
                                break Some((q_gen, req));
                            }
                            cv.wait(&mut guard);
                        }
                    };
                    if let Some((q_gen, req)) = next {
                        if tq.0.lock().0 != q_gen {
                            continue;
                        }
                        process_icon_request(req, &evt_tx);
                    }
                }
            });
        }

        for _ in 0..3 {
            let probe_rx = probe_rx.clone();
            let evt_tx = evt_tx.clone();
            thread::spawn(move || {
                while let Ok(req) = probe_rx.recv() {
                    process_icon_request(req, &evt_tx);
                }
            });
        }

        {
            let evt_tx = evt_tx.clone();
            let preview_gen = preview_gen.clone();
            thread::spawn(move || {
                let _com = init_sta();
                while let Ok(mut req) = preview_rx.recv() {
                    while let Ok(newer) = preview_rx.try_recv() {
                        req = newer;
                    }
                    if preview_gen.load(Ordering::Relaxed) != req.gen_id {
                        continue;
                    }
                    let data = build_preview(&req.path, req.is_dir, req.kind);
                    if preview_gen.load(Ordering::Relaxed) == req.gen_id {
                        let _ = evt_tx.send(FsEvent::PreviewLoaded {
                            gen_id: req.gen_id,
                            data,
                        });
                        post_wake();
                    }
                }
            });
        }

        {
            let evt_tx = evt_tx.clone();
            let index_deltas = index_deltas.clone();
            let index_enabled = index_enabled.clone();
            let index_wake_tx = index_wake_tx.clone();
            thread::spawn(move || {
                run_watcher_loop(
                    watch_rx,
                    watch_wake,
                    evt_tx,
                    index_deltas,
                    index_enabled,
                    index_wake_tx,
                );
            });
        }

        {
            let evt_tx = evt_tx.clone();
            thread::spawn(move || transfer::run_coordinator(transfer_rx, evt_tx, post_wake));
        }

        {
            let evt_tx = evt_tx.clone();
            let fsize_gen = folder_size_gen.clone();
            let csize_gen = cloud_size_gen.clone();
            thread::spawn(move || {
                run_folder_size_coordinator(fsize_rx, evt_tx, fsize_gen, csize_gen);
            });
        }

        Self {
            tx: cmd_tx,
            rx: evt_rx,
            tags,
            scan_gen,
            extract_gen,
            search_gen,
            preview_gen,
            folder_size_gen,
            cloud_size_gen,
            evt_tx,
            watch_tx,
            watch_wake,
            fast_icon_tx,
            slow_icon_tx,
            thumb_queue,
            thumb_shutdown,
            probe_tx,
            folder_size_tx: fsize_tx,
            preview_tx,
            pdf_queue,
            hash_queue,
            search_tx,
            transfer_tx,
            transfer_gen,
            index_dirty,
            index_enabled,
            index_cancel,
            index_wake_tx,
        }
    }

    pub fn invalidate_search_index(&self) {
        if self.index_enabled.load(Ordering::Relaxed) {
            self.index_dirty.store(true, Ordering::Relaxed);
            let _ = self.index_wake_tx.try_send(());
        }
    }

    pub fn request_dir(&self, pane_id: usize, dir: PathBuf, show_hidden: bool, show_system_files: bool) -> u64 {
        let gen_id = self.scan_gen[pane_id.min(1)].fetch_add(1, Ordering::Relaxed) + 1;
        if !dir.to_string_lossy().starts_with("::") {
            let _ = self.watch_tx.send(dir.clone());
            if self.watch_wake != 0 {
                unsafe {
                    let _ = SetEvent(windows::Win32::Foundation::HANDLE(self.watch_wake as *mut _));
                }
            }
        }
        let _ = self.tx.send(FsCommand::LoadDir {
            pane_id,
            gen_id,
            dir,
            show_hidden,
            show_system_files,
        });
        gen_id
    }

    pub fn request_extract_dir(&self, dir: PathBuf, show_hidden: bool) -> u64 {
        let gen_id = self.extract_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::LoadExtractDir {
            gen_id,
            dir,
            show_hidden,
        });
        gen_id
    }

    pub fn request_search(
        &self,
        pane_id: usize,
        root: PathBuf,
        raw_query: String,
        regex_mode: bool,
    ) -> u64 {
        self.request_search_roots(pane_id, vec![root], raw_query, regex_mode)
    }

    pub fn request_search_roots(
        &self,
        pane_id: usize,
        roots: Vec<PathBuf>,
        raw_query: String,
        regex_mode: bool,
    ) -> u64 {
        if !self.index_enabled.swap(true, Ordering::AcqRel) {
            let _ = self.index_wake_tx.try_send(());
        }
        let gen_id = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.search_tx.send(SearchRequest {
            pane_id,
            gen_id,
            roots,
            raw_query,
            regex_mode,
        });
        gen_id
    }

    pub fn request_hex_preview(&self, path: PathBuf) -> u64 {
        let gen_id = self.preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::ReadHexPreview { gen_id, path });
        gen_id
    }

    pub fn request_multi_hash(&self, path: PathBuf) -> u64 {
        let gen_id = self.preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::ComputeMultiHash { gen_id, path });
        gen_id
    }

    pub fn request_connect_network(
        &self,
        unc: String,
        drive_letter: Option<String>,
        username: Option<String>,
        password: Option<String>,
    ) {
        let _ = self.tx.send(FsCommand::ConnectNetwork {
            unc,
            drive_letter,
            username,
            password,
        });
    }

    pub fn request_restore_recycle(&self, paths: Option<Vec<PathBuf>>) {
        let _ = self.tx.send(FsCommand::RestoreRecycle { paths });
    }

    pub fn cancel_search(&self) {
        self.search_gen.fetch_add(1, Ordering::Relaxed);
    }

    pub fn request_preview(&self, path: PathBuf, is_dir: bool, kind: FileKind) -> u64 {
        let gen_id = self.preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let is_pdf = !is_dir
            && path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("pdf"))
                .unwrap_or(false);
        if is_pdf {
            self.pdf_queue.send(PdfCommand::OpenDoc { gen_id, path });
        } else {
            let _ = self.preview_tx.send(PreviewReq {
                gen_id,
                path,
                is_dir,
                kind,
            });
        }
        gen_id
    }

    pub fn request_hydrate_cloud(&self, path: PathBuf) {
        let _ = self.tx.send(FsCommand::HydrateCloudFile { path });
    }

    pub fn request_pdf_page(&self, gen_id: u64, path: PathBuf, page_idx: u32) {
        self.pdf_queue.send(PdfCommand::RenderPage { gen_id, path, page_idx });
    }

    pub fn request_hash(&self, path: PathBuf) {
        self.hash_queue.send(path);
    }

    pub fn bump_thumb_generation(&self) -> u64 {
        let mut guard = self.thumb_queue.0.lock();
        guard.0 = guard.0.wrapping_add(1);
        guard.1.clear();
        guard.0
    }

    pub fn request_icon_req_prioritized(&self, req: IconRequest, front: bool) {
        match req {
            IconRequest::Path { .. } => {
                let mut guard = self.thumb_queue.0.lock();
                let q_gen = guard.0;
                if front {
                    if guard.1.len() >= 4096 {
                        guard.1.pop_back();
                    }
                    guard.1.push_front((q_gen, req));
                } else if guard.1.len() < 4096 {
                    guard.1.push_back((q_gen, req));
                }
                self.thumb_queue.1.notify_one();
            }
            other => self.request_icon_req(other),
        }
    }

    pub fn request_icon_req(&self, req: IconRequest) {
        match req {
            IconRequest::Folder { .. }
            | IconRequest::Ext { .. }
            | IconRequest::Stock { .. }
            | IconRequest::IconResource { .. }
            | IconRequest::PreloadCore => {
                let _ = self.fast_icon_tx.send(req);
            }
            IconRequest::PathIconOnly { .. }
            | IconRequest::RecycleBin { .. }
            | IconRequest::ShellUri { .. } => {
                let _ = self.slow_icon_tx.send(req);
            }
            IconRequest::DirProbeBatch { .. } => {
                let _ = self.probe_tx.send(req);
            }
            IconRequest::Path { .. } => {
                self.request_icon_req_prioritized(req, true);
            }
        }
    }

    pub fn request_folder_sizes(&self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        let gen_id = self.folder_size_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.folder_size_tx.send(FolderSizeCmd::Replace { gen_id, folders });
    }

    pub fn request_folder_sizes_append(&self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        let gen_id = self.folder_size_gen.load(Ordering::Relaxed);
        let _ = self.folder_size_tx.send(FolderSizeCmd::Append { gen_id, folders });
    }

    pub fn request_cloud_folder_sizes(&self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        let gen_id = self.cloud_size_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.folder_size_tx.send(FolderSizeCmd::Cloud { gen_id, folders });
    }

    pub fn request_network(&self, pane_id: usize, container: Option<String>) -> u64 {
        let gen_id = self.scan_gen[pane_id.min(1)].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::LoadNetwork {
            pane_id,
            gen_id,
            container,
        });
        gen_id
    }

    pub fn request_home(&self, pane_id: usize, places: KnownPlaces) -> u64 {
        let gen_id = self.scan_gen[pane_id.min(1)].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::LoadHome {
            pane_id,
            gen_id,
            places,
        });
        gen_id
    }

    pub fn request_places_refresh(&self, home: PathBuf, drives: Vec<DriveInfo>) {
        let _ = self.tx.send(FsCommand::RefreshPlaces { home, drives });
    }

    pub fn request_recycle_bin(&self, pane_id: usize) -> u64 {
        let gen_id = self.scan_gen[pane_id.min(1)].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::LoadRecycleBin { pane_id, gen_id });
        gen_id
    }

    pub fn release_watch(&self, fallback: PathBuf) {
        let _ = self.watch_tx.send(fallback);
        if self.watch_wake != 0 {
            unsafe {
                let _ = SetEvent(windows::Win32::Foundation::HANDLE(self.watch_wake as *mut _));
            }
        }
    }

    pub fn request_eject_drive(&self, path: PathBuf) {
        let _ = self.tx.send(FsCommand::EjectDrive { path });
    }

    pub fn request_archive(&self, pane_id: usize, archive_path: PathBuf) -> u64 {
        let gen_id = self.scan_gen[pane_id.min(1)].fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::LoadArchive {
            pane_id,
            gen_id,
            archive_path,
        });
        gen_id
    }

    pub fn request_archive_open(&self, archive_path: PathBuf, inner_rel: String, dest_dir: PathBuf) {
        let _ = self.tx.send(FsCommand::ExtractArchiveItems {
            archive_path,
            inner_paths: vec![inner_rel],
            dest_dir,
            action: ArchiveExtractAction::OpenFile,
        });
    }

    pub fn request_archive_copy(&self, archive_path: PathBuf, inner_rels: Vec<String>, dest_dir: PathBuf) {
        let _ = self.tx.send(FsCommand::ExtractArchiveItems {
            archive_path,
            inner_paths: inner_rels,
            dest_dir,
            action: ArchiveExtractAction::CopyToClipboard,
        });
    }

    pub fn request_archive_preview(
        &self,
        archive_path: PathBuf,
        inner_rel: String,
        dest_dir: PathBuf,
        virtual_path: PathBuf,
        kind: FileKind,
    ) -> u64 {
        let gen_id = self.preview_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.tx.send(FsCommand::ExtractArchiveItems {
            archive_path,
            inner_paths: vec![inner_rel],
            dest_dir,
            action: ArchiveExtractAction::PreviewFile {
                gen_id,
                virtual_path,
                kind,
            },
        });
        gen_id
    }

    pub fn request_smart_extract(&self, archive: PathBuf) {
        self.request_extract(archive, archive::ExtractMode::Smart, None, false, true);
    }

    pub fn request_extract(
        &self,
        archive: PathBuf,
        mode: archive::ExtractMode,
        custom_dest: Option<PathBuf>,
        open_after: bool,
        overwrite: bool,
    ) {
        let _ = self.tx.send(FsCommand::SmartExtract {
            archive,
            mode,
            custom_dest,
            open_after,
            overwrite,
        });
    }

    pub fn request_compress_zip(&self, paths: Vec<PathBuf>, dest_zip: PathBuf) {
        let _ = self.tx.send(FsCommand::CompressZip { paths, dest_zip });
    }

    pub fn request_archive_drop(&self, archive_path: PathBuf, inner_rels: Vec<String>, dest_dir: PathBuf) {
        let _ = self.tx.send(FsCommand::ExtractArchiveItems {
            archive_path,
            inner_paths: inner_rels,
            dest_dir: dest_dir.clone(),
            action: ArchiveExtractAction::DropToDir { dest_dir },
        });
    }

    pub fn request_archive_drop_open_with(
        &self,
        archive_path: PathBuf,
        inner_rels: Vec<String>,
        app_path: PathBuf,
        label: String,
    ) {
        let dest_dir = archive::archive_temp_dir(&archive_path).join("open_with");
        let _ = self.tx.send(FsCommand::ExtractArchiveItems {
            archive_path,
            inner_paths: inner_rels,
            dest_dir,
            action: ArchiveExtractAction::DropOpenWith { app_path, label },
        });
    }

    pub fn request_mount_image(&self, pane_id: usize, path: PathBuf) {
        let _ = self.tx.send(FsCommand::MountImage { pane_id, path });
    }

    pub fn start_transfer(
        &self,
        kind: transfer::TransferKind,
        sources: Vec<PathBuf>,
        dest_dir: Option<PathBuf>,
        is_undo: bool,
    ) -> (u64, transfer::TransferControl) {
        let job_id = self.transfer_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let (control, conflict_rx) = transfer::create_control(job_id, kind);
        let _ = self.transfer_tx.send(transfer::TransferRequest::Start {
            job_id,
            kind,
            sources,
            dest_dir,
            is_undo,
            control: control.clone(),
            conflict_rx,
        });
        (job_id, control)
    }

    pub fn undo_move_transfer(
        &self,
        pairs: Vec<(PathBuf, PathBuf)>,
    ) -> (u64, transfer::TransferControl) {
        let job_id = self.transfer_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let (control, conflict_rx) = transfer::create_control(job_id, transfer::TransferKind::Move);
        let _ = self.transfer_tx.send(transfer::TransferRequest::MovePairsUndo {
            job_id,
            pairs,
            control: control.clone(),
            conflict_rx,
        });
        (job_id, control)
    }

    pub fn start_compress_archive(
        &self,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        opts: archive::ArchiveCompressOpts,
    ) -> (u64, transfer::TransferControl) {
        let job_id = self.transfer_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let (control, _conflict_rx) =
            transfer::create_control(job_id, transfer::TransferKind::Compress);
        let ctrl_worker = control.clone();
        let evt_tx = self.evt_tx.clone();
        thread::spawn(move || {
            let started = std::time::Instant::now();
            let dest_name = dest
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("archive")
                .to_string();
            let source_label = sources
                .first()
                .and_then(|p| p.parent())
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let label = format!("Compressing {} item(s) to {dest_name}", sources.len());
            let _ = evt_tx.send(FsEvent::TransferProgress {
                snapshot: transfer::TransferProgressSnapshot {
                    job_id,
                    kind: transfer::TransferKind::Compress,
                    label: label.clone(),
                    source_label: source_label.clone(),
                    dest_label: dest_name.clone(),
                    current_item: String::new(),
                    completed_items: 0,
                    total_items: sources.len() as u64,
                    completed_bytes: 0,
                    total_bytes: 0,
                    bytes_per_sec: 0.0,
                    eta_secs: None,
                    paused: false,
                },
            });
            post_wake();

            let mut prev_t = started;
            let mut last_emit = started;
            let mut prev_bytes = 0u64;
            let mut smooth_bps = 0.0f64;
            let mut last_items = 0u64;

            let res = archive::compress_archive_with_progress(
                &sources,
                &dest,
                &opts,
                &ctrl_worker.cancelled,
                &mut |ap| {
                    last_items = ap.completed_items;
                    let now = std::time::Instant::now();
                    if now.duration_since(last_emit) >= std::time::Duration::from_millis(60)
                        || (ap.total_bytes > 0 && ap.completed_bytes >= ap.total_bytes)
                    {
                        let dt = now.duration_since(prev_t).as_secs_f64().max(0.01);
                        let inst_bps = ap.completed_bytes.saturating_sub(prev_bytes) as f64 / dt;
                        smooth_bps = if smooth_bps <= 0.1 {
                            inst_bps
                        } else {
                            smooth_bps * 0.65 + inst_bps * 0.35
                        };
                        prev_bytes = ap.completed_bytes;
                        prev_t = now;
                        last_emit = now;
                        let eta_secs = if smooth_bps >= 1024.0 && ap.total_bytes > ap.completed_bytes {
                            Some(((ap.total_bytes - ap.completed_bytes) as f64 / smooth_bps).ceil() as u64)
                        } else {
                            None
                        };
                        let _ = evt_tx.send(FsEvent::TransferProgress {
                            snapshot: transfer::TransferProgressSnapshot {
                                job_id,
                                kind: transfer::TransferKind::Compress,
                                label: label.clone(),
                                source_label: source_label.clone(),
                                dest_label: dest_name.clone(),
                                current_item: ap.current_item,
                                completed_items: ap.completed_items,
                                total_items: ap.total_items,
                                completed_bytes: ap.completed_bytes,
                                total_bytes: ap.total_bytes,
                                bytes_per_sec: smooth_bps,
                                eta_secs,
                                paused: false,
                            },
                        });
                        post_wake();
                    }
                },
            );

            let cancelled = ctrl_worker.cancelled.load(Ordering::Relaxed);
            let errors = match res {
                Ok(()) => Vec::new(),
                Err(_) if cancelled => Vec::new(),
                Err(e) => vec![e],
            };
            let ok = errors.is_empty() && !cancelled;
            let affected_dirs = dest.parent().map(|p| vec![p.to_path_buf()]).unwrap_or_default();
            let created_paths = if ok { vec![dest.clone()] } else { Vec::new() };
            let primary_select = if ok { Some(dest) } else { None };
            let _ = evt_tx.send(FsEvent::TransferFinished {
                result: transfer::TransferResult {
                    job_id,
                    kind: transfer::TransferKind::Compress,
                    succeeded: if ok { last_items.max(1) } else { 0 },
                    skipped: 0,
                    errors,
                    cancelled,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    moved_pairs: Vec::new(),
                    created_paths,
                    affected_dirs,
                    primary_select,
                    trashed_any: false,
                    is_undo: false,
                },
            });
            post_wake();
        });
        (job_id, control)
    }

    pub fn start_extract_archive(
        &self,
        archive_path: PathBuf,
        selected_rels: Option<Vec<String>>,
        dest_dir: PathBuf,
    ) -> (u64, transfer::TransferControl) {
        let job_id = self.transfer_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let (control, _conflict_rx) =
            transfer::create_control(job_id, transfer::TransferKind::Extract);
        let ctrl_worker = control.clone();
        let evt_tx = self.evt_tx.clone();
        thread::spawn(move || {
            let started = std::time::Instant::now();
            let arc_name = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("archive")
                .to_string();
            let dest_label = dest_dir
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| dest_dir.to_string_lossy().into_owned());
            let label = format!("Extracting {arc_name} to {dest_label}");
            let total_hint = selected_rels.as_ref().map(|v| v.len() as u64).unwrap_or(1);
            let _ = evt_tx.send(FsEvent::TransferProgress {
                snapshot: transfer::TransferProgressSnapshot {
                    job_id,
                    kind: transfer::TransferKind::Extract,
                    label: label.clone(),
                    source_label: arc_name.clone(),
                    dest_label: dest_label.clone(),
                    current_item: String::new(),
                    completed_items: 0,
                    total_items: total_hint,
                    completed_bytes: 0,
                    total_bytes: 0,
                    bytes_per_sec: 0.0,
                    eta_secs: None,
                    paused: false,
                },
            });
            post_wake();

            let mut prev_t = started;
            let mut last_emit = started;
            let mut prev_bytes = 0u64;
            let mut smooth_bps = 0.0f64;
            let mut last_items = 0u64;

            let res = archive::extract_archive_with_progress(
                &archive_path,
                selected_rels.as_deref(),
                &dest_dir,
                &ctrl_worker.cancelled,
                &mut |ap| {
                    last_items = ap.completed_items;
                    let now = std::time::Instant::now();
                    if now.duration_since(last_emit) >= std::time::Duration::from_millis(60)
                        || (ap.total_bytes > 0 && ap.completed_bytes >= ap.total_bytes)
                    {
                        let dt = now.duration_since(prev_t).as_secs_f64().max(0.01);
                        let inst_bps = ap.completed_bytes.saturating_sub(prev_bytes) as f64 / dt;
                        smooth_bps = if smooth_bps <= 0.1 {
                            inst_bps
                        } else {
                            smooth_bps * 0.65 + inst_bps * 0.35
                        };
                        prev_bytes = ap.completed_bytes;
                        prev_t = now;
                        last_emit = now;
                        let eta_secs = if smooth_bps >= 1024.0 && ap.total_bytes > ap.completed_bytes {
                            Some(((ap.total_bytes - ap.completed_bytes) as f64 / smooth_bps).ceil() as u64)
                        } else {
                            None
                        };
                        let _ = evt_tx.send(FsEvent::TransferProgress {
                            snapshot: transfer::TransferProgressSnapshot {
                                job_id,
                                kind: transfer::TransferKind::Extract,
                                label: label.clone(),
                                source_label: arc_name.clone(),
                                dest_label: dest_label.clone(),
                                current_item: ap.current_item,
                                completed_items: ap.completed_items,
                                total_items: ap.total_items,
                                completed_bytes: ap.completed_bytes,
                                total_bytes: ap.total_bytes,
                                bytes_per_sec: smooth_bps,
                                eta_secs,
                                paused: false,
                            },
                        });
                        post_wake();
                    }
                },
            );

            let cancelled = ctrl_worker.cancelled.load(Ordering::Relaxed);
            let (created_paths, errors) = match res {
                Ok(paths) => (paths, Vec::new()),
                Err(_) if cancelled => (Vec::new(), Vec::new()),
                Err(e) => (Vec::new(), vec![e]),
            };
            let ok = errors.is_empty() && !cancelled;
            let succeeded = if ok {
                last_items.max(created_paths.len() as u64).max(1)
            } else {
                0
            };
            let primary_select = created_paths.first().cloned();
            let _ = evt_tx.send(FsEvent::TransferFinished {
                result: transfer::TransferResult {
                    job_id,
                    kind: transfer::TransferKind::Extract,
                    succeeded,
                    skipped: 0,
                    errors,
                    cancelled,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    moved_pairs: Vec::new(),
                    created_paths,
                    affected_dirs: vec![dest_dir],
                    primary_select,
                    trashed_any: false,
                    is_undo: false,
                },
            });
            post_wake();
        });
        (job_id, control)
    }
}

pub fn archive_extract_toast_key(path: &Path) -> String {
    format!("extract:{}", path.to_string_lossy().to_ascii_lowercase())
}

pub fn archive_drop_toast_key(path: &Path) -> String {
    format!("drop:{}", path.to_string_lossy().to_ascii_lowercase())
}

pub fn archive_clip_toast_key(path: &Path) -> String {
    format!("clip:{}", path.to_string_lossy().to_ascii_lowercase())
}

pub fn zip_toast_key(path: &Path) -> String {
    format!("zip:{}", path.to_string_lossy().to_ascii_lowercase())
}

pub struct CloudProviderSpec {
    pub name: &'static str,
    pub info_url: &'static str,
}

pub const SUPPORTED_CLOUD_PROVIDERS: &[CloudProviderSpec] = &[
    CloudProviderSpec { name: "OneDrive", info_url: "https://www.microsoft.com/en-us/microsoft-365/onedrive/download" },
    CloudProviderSpec { name: "Google Drive", info_url: "https://www.google.com/drive/download" },
    CloudProviderSpec { name: "iCloud", info_url: "https://support.apple.com/103232" },
    CloudProviderSpec { name: "Box", info_url: "https://www.box.com/resources/downloads" },
    CloudProviderSpec { name: "Dropbox", info_url: "https://www.dropbox.com/install" },
    CloudProviderSpec { name: "Mega", info_url: "https://mega.io/desktop" },
    CloudProviderSpec { name: "Nextcloud", info_url: "https://nextcloud.com/install" },
    CloudProviderSpec { name: "Yandex", info_url: "https://360.yandex.com/disk/download" },
    CloudProviderSpec { name: "Jottacloud", info_url: "https://www.jottacloud.com/download" },
    CloudProviderSpec { name: "SynologyDrive", info_url: "https://www.synology.com/support/download" },
    CloudProviderSpec { name: "pCloud Drive", info_url: "https://www.pcloud.com/download-free-online-cloud-file-storage.html" },
    CloudProviderSpec { name: "Nutstore", info_url: "https://www.jianguoyun.com/s/downloads" },
    CloudProviderSpec { name: "Seadrive", info_url: "https://www.seafile.com/en/download" },
    CloudProviderSpec { name: "Autodesk", info_url: "https://drive.autodesk.com" },
    CloudProviderSpec { name: "ownCloud", info_url: "https://owncloud.com/desktop-app" },
    CloudProviderSpec { name: "Lucid Link", info_url: "https://www.lucidlink.com/download" },
    CloudProviderSpec { name: "Infomaniak kDrive", info_url: "https://www.infomaniak.com/kdrive" },
    CloudProviderSpec { name: "Proton Drive", info_url: "https://proton.me/drive/download" },
    CloudProviderSpec { name: "MagentaCLOUD", info_url: "https://cloud.telekom-dienste.de/software-apps" },
    CloudProviderSpec { name: "Sync.com", info_url: "https://www.sync.com/install/" },
    CloudProviderSpec { name: "OX Drive", info_url: "https://www.open-xchange.com/products/ox-drive" },
];

fn is_onedrive_installed() -> bool {
    let candidates = [
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Microsoft").join("OneDrive").join("OneDrive.exe")),
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Microsoft OneDrive").join("OneDrive.exe")),
        std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join("Microsoft OneDrive").join("OneDrive.exe")),
    ];
    candidates.into_iter().flatten().any(|p| p.is_file())
}

fn is_google_drive_installed() -> bool {
    let exe_candidates = [
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Google").join("Drive File Stream")),
        std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join("Google").join("Drive File Stream")),
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Google").join("DriveFS")),
    ];
    if exe_candidates.into_iter().flatten().any(|p| p.is_dir()) {
        return true;
    }
    unsafe {
        for (root, key) in [
            (HKEY_CURRENT_USER, w!("Software\\Google\\DriveFS")),
            (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Google\\DriveFS")),
        ] {
            let mut h = HKEY::default();
            if RegOpenKeyExW(root, key, Some(0), KEY_READ, &mut h).is_ok() {
                let _ = RegCloseKey(h);
                return true;
            }
        }
    }
    false
}

fn parse_ver_key(name: &str) -> Vec<u32> {
    name.split('.')
        .map(|s| s.parse::<u32>().unwrap_or(0))
        .collect()
}

fn norm_cloud_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn encode_sqlite_uri_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            _ => out.push(ch),
        }
    }
    format!("file:///{out}?mode=ro&immutable=1")
}

fn discover_google_drive_exe() -> Option<PathBuf> {
    let mut best: Option<(Vec<u32>, PathBuf)> = None;
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        let Some(base) = std::env::var_os(env_key) else {
            continue;
        };
        let stream_dir = PathBuf::from(base).join("Google").join("Drive File Stream");
        let Ok(rd) = std::fs::read_dir(&stream_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let exe = p.join("GoogleDriveFS.exe");
            if exe.is_file() {
                let ver = parse_ver_key(&entry.file_name().to_string_lossy());
                if best.as_ref().is_none_or(|(b, _)| ver > *b) {
                    best = Some((ver, exe));
                }
            }
        }
        let direct = stream_dir.join("GoogleDriveFS.exe");
        if best.is_none() && direct.is_file() {
            best = Some((Vec::new(), direct));
        }
    }
    best.map(|(_, p)| p)
}

fn discover_proton_drive_exe() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Proton").join("Drive").join("ProtonDrive.exe")),
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Programs").join("Proton").join("Drive").join("ProtonDrive.exe")),
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Proton").join("Proton Drive").join("ProtonDrive.exe")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

fn is_proton_drive_configured() -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let p = PathBuf::from(local).join("Proton").join("Proton Drive");
    p.is_dir() && dir_has_real_entries(&p)
}

fn discover_proton_drive_roots(home: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut out = Vec::new();
    for rel in ["Proton Drive", "ProtonDrive"] {
        let base = home.join(rel);
        if !base.is_dir() {
            continue;
        }
        let mut sub_accounts = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&base) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if !name.starts_with('.') && name != "desktop.ini" {
                        if p.join("My files").is_dir() || p.join("Other computers").is_dir() {
                            sub_accounts.push((p, Some(name)));
                        }
                    }
                }
            }
        }
        if !sub_accounts.is_empty() {
            out.extend(sub_accounts);
        } else if dir_has_real_entries(&base) {
            out.push((base, None));
        }
    }
    out
}

fn read_varint(buf: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while i < buf.len() {
        let b = buf[i];
        i += 1;
        val |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((val, i));
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn parse_driveway_account_pb(buf: &[u8]) -> (Option<String>, Option<u64>, Option<u64>) {
    let mut email = None;
    let mut total = None;
    let mut used = None;
    let mut i = 0usize;
    while i < buf.len() {
        let Some((tag, ni)) = read_varint(buf, i) else { break };
        i = ni;
        let field = tag >> 3;
        let wt = tag & 7;
        match wt {
            0 => {
                let Some((_, n2)) = read_varint(buf, i) else { break };
                i = n2;
            }
            2 => {
                let Some((len, n2)) = read_varint(buf, i) else { break };
                let end = n2.saturating_add(len as usize);
                if end > buf.len() {
                    break;
                }
                let sub = &buf[n2..end];
                i = end;
                if field == 2 {
                    let mut j = 0usize;
                    while j < sub.len() {
                        let Some((t2, nj)) = read_varint(sub, j) else { break };
                        j = nj;
                        let f2 = t2 >> 3;
                        match t2 & 7 {
                            0 => {
                                let Some((_, n3)) = read_varint(sub, j) else { break };
                                j = n3;
                            }
                            2 => {
                                let Some((l2, n3)) = read_varint(sub, j) else { break };
                                let e2 = n3.saturating_add(l2 as usize);
                                if e2 > sub.len() {
                                    break;
                                }
                                let sub2 = &sub[n3..e2];
                                j = e2;
                                if f2 == 1 {
                                    let mut k = 0usize;
                                    while k < sub2.len() {
                                        let Some((t3, nk)) = read_varint(sub2, k) else { break };
                                        k = nk;
                                        match t3 & 7 {
                                            0 => {
                                                let Some((_, n4)) = read_varint(sub2, k) else { break };
                                                k = n4;
                                            }
                                            2 => {
                                                let Some((l3, n4)) = read_varint(sub2, k) else { break };
                                                let e3 = n4.saturating_add(l3 as usize);
                                                if e3 > sub2.len() {
                                                    break;
                                                }
                                                let bytes = &sub2[n4..e3];
                                                k = e3;
                                                if (t3 >> 3) == 8 {
                                                    if let Ok(s) = std::str::from_utf8(bytes) {
                                                        if s.contains('@') && !s.is_empty() {
                                                            email = Some(s.to_string());
                                                        }
                                                    }
                                                }
                                            }
                                            1 => k = k.saturating_add(8),
                                            5 => k = k.saturating_add(4),
                                            _ => break,
                                        }
                                    }
                                } else if f2 == 3 {
                                    let mut k = 0usize;
                                    while k < sub2.len() {
                                        let Some((t3, nk)) = read_varint(sub2, k) else { break };
                                        k = nk;
                                        match t3 & 7 {
                                            0 => {
                                                let Some((_, n4)) = read_varint(sub2, k) else { break };
                                                k = n4;
                                            }
                                            2 => {
                                                let Some((l3, n4)) = read_varint(sub2, k) else { break };
                                                let e3 = n4.saturating_add(l3 as usize);
                                                if e3 > sub2.len() {
                                                    break;
                                                }
                                                let qsub = &sub2[n4..e3];
                                                k = e3;
                                                if (t3 >> 3) == 1 {
                                                    let mut m = 0usize;
                                                    while m < qsub.len() {
                                                        let Some((t4, nm)) = read_varint(qsub, m) else { break };
                                                        m = nm;
                                                        match t4 & 7 {
                                                            0 => {
                                                                let Some((val, n5)) = read_varint(qsub, m) else { break };
                                                                m = n5;
                                                                if (t4 >> 3) == 1 && val > 0 {
                                                                    total = Some(val);
                                                                } else if (t4 >> 3) == 3 {
                                                                    used = Some(val);
                                                                }
                                                            }
                                                            2 => {
                                                                let Some((l4, n5)) = read_varint(qsub, m) else { break };
                                                                m = n5.saturating_add(l4 as usize);
                                                            }
                                                            1 => m = m.saturating_add(8),
                                                            5 => m = m.saturating_add(4),
                                                            _ => break,
                                                        }
                                                    }
                                                }
                                            }
                                            1 => k = k.saturating_add(8),
                                            5 => k = k.saturating_add(4),
                                            _ => break,
                                        }
                                    }
                                }
                            }
                            1 => j = j.saturating_add(8),
                            5 => j = j.saturating_add(4),
                            _ => break,
                        }
                    }
                }
            }
            1 => i = i.saturating_add(8),
            5 => i = i.saturating_add(4),
            _ => break,
        }
    }
    (email, used, total)
}

fn read_google_drive_metadata_db() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let drivefs_dir = PathBuf::from(local).join("Google").join("DriveFS");
    if let Some(tok) = reg_read_sz(HKEY_CURRENT_USER, "Software\\Google\\DriveFS", w!("CurrentAccountToken")) {
        let p = drivefs_dir.join(tok).join("metadata_sqlite_db");
        if p.is_file() {
            return Some(p);
        }
    }
    let rd = std::fs::read_dir(&drivefs_dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.len() >= 10 && name.bytes().all(|b| b.is_ascii_digit()) {
            let p = entry.path().join("metadata_sqlite_db");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn read_google_drive_account_meta() -> (Option<String>, Option<u64>, Option<u64>) {
    let Some(db_path) = read_google_drive_metadata_db() else {
        return (None, None, None);
    };
    type OpenV2 = unsafe extern "C" fn(*const std::ffi::c_char, *mut *mut std::ffi::c_void, i32, *const std::ffi::c_char) -> i32;
    type PrepareV2 = unsafe extern "C" fn(*mut std::ffi::c_void, *const std::ffi::c_char, i32, *mut *mut std::ffi::c_void, *mut *const std::ffi::c_char) -> i32;
    type Step = unsafe extern "C" fn(*mut std::ffi::c_void) -> i32;
    type ColBlob = unsafe extern "C" fn(*mut std::ffi::c_void, i32) -> *const u8;
    type ColBytes = unsafe extern "C" fn(*mut std::ffi::c_void, i32) -> i32;
    type Finalize = unsafe extern "C" fn(*mut std::ffi::c_void) -> i32;
    type Close = unsafe extern "C" fn(*mut std::ffi::c_void) -> i32;

    #[derive(Clone, Copy)]
    struct SqliteApi {
        open_v2: OpenV2,
        prepare_v2: PrepareV2,
        step: Step,
        col_blob: ColBlob,
        col_bytes: ColBytes,
        finalize: Finalize,
        close: Close,
    }
    static API: std::sync::OnceLock<Option<SqliteApi>> = std::sync::OnceLock::new();
    let Some(api) = *API.get_or_init(|| unsafe {
        let lib = LoadLibraryW(w!("winsqlite3.dll")).ok()?;
        let (Some(p_open), Some(p_prep), Some(p_step), Some(p_blob), Some(p_bytes), Some(p_fin), Some(p_close)) = (
            GetProcAddress(lib, windows::core::s!("sqlite3_open_v2")),
            GetProcAddress(lib, windows::core::s!("sqlite3_prepare_v2")),
            GetProcAddress(lib, windows::core::s!("sqlite3_step")),
            GetProcAddress(lib, windows::core::s!("sqlite3_column_blob")),
            GetProcAddress(lib, windows::core::s!("sqlite3_column_bytes")),
            GetProcAddress(lib, windows::core::s!("sqlite3_finalize")),
            GetProcAddress(lib, windows::core::s!("sqlite3_close")),
        ) else {
            let _ = FreeLibrary(lib);
            return None;
        };
        Some(SqliteApi {
            open_v2: std::mem::transmute(p_open),
            prepare_v2: std::mem::transmute(p_prep),
            step: std::mem::transmute(p_step),
            col_blob: std::mem::transmute(p_blob),
            col_bytes: std::mem::transmute(p_bytes),
            finalize: std::mem::transmute(p_fin),
            close: std::mem::transmute(p_close),
        })
    }) else {
        return (None, None, None);
    };

    unsafe {
        let uri = encode_sqlite_uri_path(&db_path);
        let Ok(c_uri) = std::ffi::CString::new(uri) else {
            return (None, None, None);
        };
        let mut db: *mut std::ffi::c_void = std::ptr::null_mut();
        if (api.open_v2)(c_uri.as_ptr(), &mut db, 0x0000_0001 | 0x0000_0040, std::ptr::null()) != 0 || db.is_null() {
            if !db.is_null() {
                let _ = (api.close)(db);
            }
            return (None, None, None);
        }

        let sql = c"SELECT value FROM properties WHERE property='driveway_account'";
        let mut stmt: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut out = (None, None, None);
        if (api.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) == 0 && !stmt.is_null() {
            if (api.step)(stmt) == 100 {
                let ptr = (api.col_blob)(stmt, 0);
                let len = (api.col_bytes)(stmt, 0);
                if !ptr.is_null() && len > 0 {
                    let slice = std::slice::from_raw_parts(ptr, len as usize);
                    out = parse_driveway_account_pb(slice);
                }
            }
            let _ = (api.finalize)(stmt);
        }
        let _ = (api.close)(db);
        out
    }
}

fn is_google_drive_account_configured() -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let drivefs_dir = PathBuf::from(local).join("Google").join("DriveFS");
    let Ok(rd) = std::fs::read_dir(&drivefs_dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.len() >= 10 && name.bytes().all(|b| b.is_ascii_digit()) {
            let p = entry.path();
            if p.join("enabled").exists() || p.join("metadata_sqlite_db").is_file() {
                return true;
            }
        }
    }
    false
}

fn is_dropbox_installed() -> bool {
    let candidates = [
        std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join("Dropbox").join("Client").join("Dropbox.exe")),
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Dropbox").join("Client").join("Dropbox.exe")),
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Dropbox").join("Dropbox.exe")),
    ];
    candidates.into_iter().flatten().any(|p| p.is_file())
}

fn dir_has_google_drive_marker(p: &Path) -> bool {
    p.join(".tmp.drivedownload").is_dir()
        || p.join(".shortcut-targets-by-id").is_dir()
        || p.join("My Drive").is_dir()
}

fn dir_has_real_entries(p: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(p) else {
        return false;
    };
    for item in rd.flatten().take(8) {
        let name = item.file_name().to_string_lossy().to_ascii_lowercase();
        if name != "desktop.ini" && name != "thumbs.db" {
            return true;
        }
    }
    false
}

pub fn discover_cloud_drives(home: &Path, drives: &[DriveInfo]) -> Vec<CloudDriveInfo> {
    let mut cloud_drives: Vec<CloudDriveInfo> = Vec::new();
    let push_unique = |list: &mut Vec<CloudDriveInfo>, info: CloudDriveInfo| {
        if info.launch_exe.is_none() && !info.path.is_dir() {
            return;
        }
        if info.launch_exe.is_some()
            && info.path.as_os_str().is_empty()
            && list.iter().any(|e| e.provider == info.provider)
        {
            return;
        }
        if !info.path.as_os_str().is_empty() {
            let key = norm_cloud_path(&info.path);
            if let Some(existing) = list.iter_mut().find(|e| norm_cloud_path(&e.path) == key) {
                if existing.account_label.is_none() && info.account_label.is_some() {
                    existing.account_label = info.account_label;
                }
                if existing.icon_spec.is_none() && info.icon_spec.is_some() {
                    existing.icon_spec = info.icon_spec;
                }
                if existing.quota_used_bytes.is_none() && info.quota_used_bytes.is_some() {
                    existing.quota_used_bytes = info.quota_used_bytes;
                }
                if existing.quota_total_bytes.is_none() && info.quota_total_bytes.is_some() {
                    existing.quota_total_bytes = info.quota_total_bytes;
                }
                if existing.launch_exe.is_none() && info.launch_exe.is_some() {
                    existing.launch_exe = info.launch_exe;
                }
                existing.is_sync_root |= info.is_sync_root;
                existing.is_virtual_drive |= info.is_virtual_drive;
                return;
            }
        }
        list.push(info);
    };

    let onedrive_installed = is_onedrive_installed();
    let gdrive_installed = is_google_drive_installed();
    let gdrive_meta = if gdrive_installed {
        read_google_drive_account_meta()
    } else {
        (None, None, None)
    };
    let dropbox_installed = is_dropbox_installed();

    let od_accounts = discover_onedrive_registry_folders();
    for info in od_accounts {
        push_unique(&mut cloud_drives, info);
    }
    if onedrive_installed {
        for env_key in ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"] {
            if let Some(val) = std::env::var_os(env_key) {
                let p = PathBuf::from(val);
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("OneDrive")
                    .to_string();
                push_unique(
                    &mut cloud_drives,
                    CloudDriveInfo {
                        name,
                        provider: CloudProvider::OneDrive,
                        path: p,
                        account_label: None,
                        icon_spec: None,
                        is_sync_root: true,
                        is_virtual_drive: false,
                        launch_exe: None,
                        quota_used_bytes: None,
                        quota_total_bytes: None,
                    },
                );
            }
        }
    }

    for info in discover_sync_root_manager() {
        if info.provider == CloudProvider::OneDrive && !onedrive_installed && info.account_label.is_none() {
            continue;
        }
        push_unique(&mut cloud_drives, info);
    }

    for p in discover_google_drive_mount() {
        push_unique(
            &mut cloud_drives,
            CloudDriveInfo {
                name: "Google Drive".to_string(),
                provider: CloudProvider::GoogleDrive,
                path: p,
                account_label: gdrive_meta.0.clone(),
                icon_spec: None,
                is_sync_root: true,
                is_virtual_drive: true,
                launch_exe: None,
                quota_used_bytes: gdrive_meta.1,
                quota_total_bytes: gdrive_meta.2,
            },
        );
    }

    if dropbox_installed {
        for base_env in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(base_env) {
                let info_p = PathBuf::from(base).join("Dropbox").join("info.json");
                if let Ok(text) = std::fs::read_to_string(info_p) {
                    for (p, acct_tag) in parse_dropbox_info_entries(&text) {
                        let name = match acct_tag.as_deref() {
                            Some("business") => "Dropbox Business".to_string(),
                            Some("personal") => "Dropbox".to_string(),
                            _ => "Dropbox".to_string(),
                        };
                        push_unique(
                            &mut cloud_drives,
                            CloudDriveInfo {
                                name,
                                provider: CloudProvider::Dropbox,
                                path: p,
                                account_label: acct_tag.map(|t| {
                                    let mut c = t.chars();
                                    match c.next() {
                                        Some(first) => first.to_ascii_uppercase().to_string() + c.as_str(),
                                        None => t,
                                    }
                                }),
                                icon_spec: None,
                                is_sync_root: true,
                                is_virtual_drive: false,
                                launch_exe: None,
                                quota_used_bytes: None,
                                quota_total_bytes: None,
                            },
                        );
                    }
                }
            }
        }
    }

    if let Some(appdata) = std::env::var_os("APPDATA") {
        let appdata_p = PathBuf::from(appdata);
        for (label, provider, rel_cfg) in [
            ("Nextcloud", CloudProvider::Nextcloud, Path::new("Nextcloud").join("nextcloud.cfg")),
            ("ownCloud", CloudProvider::OwnCloud, Path::new("ownCloud").join("owncloud.cfg")),
        ] {
            if let Ok(text) = std::fs::read_to_string(appdata_p.join(rel_cfg)) {
                for p in parse_sync_cfg_local_paths(&text) {
                    push_unique(
                        &mut cloud_drives,
                        CloudDriveInfo {
                            name: label.to_string(),
                            provider,
                            path: p,
                            account_label: None,
                            icon_spec: None,
                            is_sync_root: false,
                            is_virtual_drive: false,
                            launch_exe: None,
                            quota_used_bytes: None,
                            quota_total_bytes: None,
                        },
                    );
                }
            }
        }
    }

    let known_folders: &[(&str, &str)] = &[
        ("Google Drive", "Google Drive"),
        ("Google Drive", "My Drive"),
        ("iCloud", "iCloudDrive"),
        ("Box", "Box"),
        ("Box", "Box Sync"),
        ("Dropbox", "Dropbox"),
        ("Mega", "MEGA"),
        ("Mega", "MEGAsync"),
        ("Nextcloud", "Nextcloud"),
        ("Yandex", "YandexDisk"),
        ("Yandex", "Yandex.Disk"),
        ("Jottacloud", "Jottacloud"),
        ("SynologyDrive", "SynologyDrive"),
        ("pCloud Drive", "pCloudDrive"),
        ("Nutstore", "Nutstore"),
        ("Nutstore", "Nutstore Files"),
        ("Seadrive", "SeaDrive"),
        ("Autodesk", "ACCDocs"),
        ("Autodesk", "Autodesk Docs"),
        ("ownCloud", "ownCloud"),
        ("Infomaniak kDrive", "kDrive"),
        ("Proton Drive", "Proton Drive"),
        ("Proton Drive", "ProtonDrive"),
        ("MagentaCLOUD", "MagentaCLOUD"),
        ("Sync.com", "Sync"),
        ("OX Drive", "OX Drive"),
    ];
    for (display, rel) in known_folders {
        let p = home.join(rel);
        if !p.is_dir() {
            continue;
        }
        let provider = CloudProvider::from_name(display);
        let allowed = match provider {
            CloudProvider::GoogleDrive => gdrive_installed || dir_has_google_drive_marker(&p),
            CloudProvider::Dropbox => dropbox_installed || p.join(".dropbox").exists(),
            _ => dir_has_real_entries(&p),
        };
        if allowed {
            push_unique(
                &mut cloud_drives,
                CloudDriveInfo {
                    name: (*display).to_string(),
                    provider,
                    path: p,
                    account_label: None,
                    icon_spec: None,
                    is_sync_root: false,
                    is_virtual_drive: false,
                    launch_exe: None,
                    quota_used_bytes: None,
                    quota_total_bytes: None,
                },
            );
        }
    }

    for d in drives {
        let lower = d.label.to_ascii_lowercase();
        let matched = if lower.contains("google drive") || dir_has_google_drive_marker(&d.path) {
            Some(("Google Drive", CloudProvider::GoogleDrive))
        } else if lower.contains("pcloud") {
            Some(("pCloud Drive", CloudProvider::PCloud))
        } else if lower.contains("seadrive") {
            Some(("Seadrive", CloudProvider::Other))
        } else if lower.contains("lucid") {
            Some(("Lucid Link", CloudProvider::Other))
        } else {
            None
        };
        if let Some((name, provider)) = matched {
            let (acct, qused, qtotal) = if provider == CloudProvider::GoogleDrive {
                (gdrive_meta.0.clone(), gdrive_meta.1, gdrive_meta.2)
            } else {
                (None, None, None)
            };
            push_unique(
                &mut cloud_drives,
                CloudDriveInfo {
                    name: name.to_string(),
                    provider,
                    path: d.path.clone(),
                    account_label: acct,
                    icon_spec: None,
                    is_sync_root: false,
                    is_virtual_drive: true,
                    launch_exe: None,
                    quota_used_bytes: qused,
                    quota_total_bytes: qtotal,
                },
            );
        }
    }

    let proton_exe = discover_proton_drive_exe();
    for (p, acct) in discover_proton_drive_roots(home) {
        push_unique(
            &mut cloud_drives,
            CloudDriveInfo {
                name: "Proton Drive".to_string(),
                provider: CloudProvider::ProtonDrive,
                path: p,
                account_label: acct,
                icon_spec: None,
                is_sync_root: true,
                is_virtual_drive: false,
                launch_exe: proton_exe.clone(),
                quota_used_bytes: None,
                quota_total_bytes: None,
            },
        );
    }

    if !cloud_drives.iter().any(|c| c.provider == CloudProvider::GoogleDrive)
        && is_google_drive_account_configured()
    {
        if let Some(exe) = discover_google_drive_exe() {
            push_unique(
                &mut cloud_drives,
                CloudDriveInfo {
                    name: "Google Drive".to_string(),
                    provider: CloudProvider::GoogleDrive,
                    path: PathBuf::new(),
                    account_label: gdrive_meta
                        .0
                        .clone()
                        .or_else(|| Some("Not running · Click to start".to_string())),
                    icon_spec: None,
                    is_sync_root: true,
                    is_virtual_drive: true,
                    launch_exe: Some(exe),
                    quota_used_bytes: gdrive_meta.1,
                    quota_total_bytes: gdrive_meta.2,
                },
            );
        }
    }

    if !cloud_drives.iter().any(|c| c.provider == CloudProvider::ProtonDrive)
        && is_proton_drive_configured()
    {
        if let Some(exe) = proton_exe {
            push_unique(
                &mut cloud_drives,
                CloudDriveInfo {
                    name: "Proton Drive".to_string(),
                    provider: CloudProvider::ProtonDrive,
                    path: PathBuf::new(),
                    account_label: Some("Not running · Click to start".to_string()),
                    icon_spec: None,
                    is_sync_root: true,
                    is_virtual_drive: false,
                    launch_exe: Some(exe),
                    quota_used_bytes: None,
                    quota_total_bytes: None,
                },
            );
        }
    }

    cloud_drives
}

trait PathEqAscii {
    fn eq_ignore_ascii_case(&self, other: &Path) -> bool;
}

impl PathEqAscii for PathBuf {
    fn eq_ignore_ascii_case(&self, other: &Path) -> bool {
        self.to_string_lossy().eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

pub fn parse_dropbox_info_entries(json_text: &str) -> Vec<(PathBuf, Option<String>)> {
    let mut out = Vec::new();
    let mut rest = json_text;
    let mut pos = 0usize;
    while let Some(idx) = rest.find("\"path\"") {
        let abs = pos + idx;
        let prefix = &json_text[..abs];
        let tag = match (prefix.rfind("\"personal\""), prefix.rfind("\"business\"")) {
            (Some(p), Some(b)) => {
                if p > b { Some("personal".to_string()) } else { Some("business".to_string()) }
            }
            (Some(_), None) => Some("personal".to_string()),
            (None, Some(_)) => Some("business".to_string()),
            (None, None) => None,
        };
        rest = &rest[idx + 6..];
        pos += idx + 6;
        let Some(colon) = rest.find(':') else { break };
        let after_colon = rest[colon + 1..].trim_start();
        let skipped = rest.len() - after_colon.len();
        rest = after_colon;
        pos += skipped;
        if let Some(after_q) = rest.strip_prefix('"') {
            pos += 1;
            let mut raw = String::new();
            let mut chars = after_q.char_indices().peekable();
            let mut consumed = 0usize;
            while let Some((ci, ch)) = chars.next() {
                consumed = ci + ch.len_utf8();
                if ch == '\\' {
                    if let Some((_, esc)) = chars.next() {
                        consumed += esc.len_utf8();
                        match esc {
                            '\\' => raw.push('\\'),
                            '/' => raw.push('/'),
                            '"' => raw.push('"'),
                            'u' => {
                                let mut hex = String::with_capacity(4);
                                for _ in 0..4 {
                                    if let Some((_, hc)) = chars.next() {
                                        consumed += hc.len_utf8();
                                        hex.push(hc);
                                    }
                                }
                                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                                    if let Some(dc) = char::from_u32(code) {
                                        raw.push(dc);
                                    }
                                }
                            }
                            other => raw.push(other),
                        }
                    }
                } else if ch == '"' {
                    break;
                } else {
                    raw.push(ch);
                }
            }
            if !raw.is_empty() {
                out.push((PathBuf::from(raw.replace('/', "\\")), tag));
            }
            rest = &after_q[consumed..];
            pos += consumed;
        }
    }
    out
}

pub fn parse_dropbox_info_paths(json_text: &str) -> Vec<PathBuf> {
    parse_dropbox_info_entries(json_text)
        .into_iter()
        .map(|(p, _)| p)
        .collect()
}

pub fn parse_sync_cfg_local_paths(cfg_text: &str) -> Vec<PathBuf> {
    cfg_text
        .lines()
        .filter_map(|line| {
            let (k, v) = line.split_once('=')?;
            let kl = k.trim().to_ascii_lowercase();
            if kl == "localpath" || kl.ends_with("\\localpath") || kl.ends_with("/localpath") {
                let cleaned = v.trim().trim_matches('"').replace('/', "\\");
                if !cleaned.is_empty() {
                    return Some(PathBuf::from(cleaned));
                }
            }
            None
        })
        .collect()
}

fn friendly_sync_provider(raw_id: &str) -> String {
    let base = raw_id.split('!').next().unwrap_or(raw_id);
    let lower = base.to_ascii_lowercase();
    if lower.contains("onedrive") {
        "OneDrive".into()
    } else if lower.contains("googledrive") || lower.contains("google") {
        "Google Drive".into()
    } else if lower.contains("icloud") {
        "iCloud".into()
    } else if lower.contains("dropbox") {
        "Dropbox".into()
    } else if lower == "box"
        || lower.starts_with("box ")
        || lower.starts_with("box_")
        || lower.starts_with("box.")
        || lower.contains("boxdrive")
        || lower.contains("boxsync")
    {
        "Box".into()
    } else if lower.contains("proton") {
        "Proton Drive".into()
    } else if lower.contains("nextcloud") {
        "Nextcloud".into()
    } else if lower.contains("owncloud") {
        "ownCloud".into()
    } else if lower.contains("pcloud") {
        "pCloud Drive".into()
    } else if lower.contains("mega") {
        "Mega".into()
    } else if lower.contains("synology") {
        "SynologyDrive".into()
    } else if lower.contains("kdrive") {
        "Infomaniak kDrive".into()
    } else {
        base.to_string()
    }
}

fn reg_read_sz(root: HKEY, subkey: &str, value_name: PCWSTR) -> Option<String> {
    let sub_w = to_wide_null(subkey);
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    unsafe {
        if RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            value_name,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
        .is_ok()
        {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn discover_sync_root_manager() -> Vec<CloudDriveInfo> {
    let mut out = Vec::new();
    let bases = [
        (HKEY_CURRENT_USER, "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager"),
    ];
    for (root_key, subkey_str) in bases {
        let subkey_w = to_wide_null(subkey_str);
        unsafe {
            let mut h_mgr = HKEY::default();
            if RegOpenKeyExW(root_key, PCWSTR(subkey_w.as_ptr()), Some(0), KEY_READ, &mut h_mgr).is_err() {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut sub_buf = [0u16; 256];
                let mut sub_len = sub_buf.len() as u32;
                if RegEnumKeyExW(h_mgr, idx, Some(PWSTR(sub_buf.as_mut_ptr())), &mut sub_len, None, None, None, None).is_err() {
                    break;
                }
                idx += 1;
                let sub_name = String::from_utf16_lossy(&sub_buf[..sub_len as usize]);
                let lower_sub = sub_name.to_ascii_lowercase();
                if lower_sub.contains("crossdevice") || lower_sub.contains("phonelink") || lower_sub.contains("yourphone") {
                    continue;
                }
                let entry_key = format!("{subkey_str}\\{sub_name}");
                let fallback_name = friendly_sync_provider(&sub_name);
                let display_name = reg_read_sz(root_key, &entry_key, w!("DisplayNameResource"))
                    .map(|r| shell_verbs::resolve_indirect_string(&r))
                    .filter(|s| !s.is_empty() && !s.starts_with('@'))
                    .unwrap_or(fallback_name);
                let provider = CloudProvider::from_name(&format!("{sub_name} {display_name}"));
                let icon_spec = reg_read_sz(root_key, &entry_key, w!("IconResource"));

                let roots_key = format!("{entry_key}\\UserSyncRoots");
                let roots_w = to_wide_null(&roots_key);
                let hives: &[HKEY] = if root_key == HKEY_LOCAL_MACHINE {
                    &[HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
                } else {
                    &[HKEY_CURRENT_USER]
                };
                for &hive in hives {
                    let mut h_roots = HKEY::default();
                    if RegOpenKeyExW(hive, PCWSTR(roots_w.as_ptr()), Some(0), KEY_READ, &mut h_roots).is_ok() {
                        let mut v_idx = 0u32;
                        loop {
                            let mut val_name = [0u16; 256];
                            let mut val_name_len = val_name.len() as u32;
                            let mut val_data = [0u16; 512];
                            let mut val_bytes = (val_data.len() * 2) as u32;
                            if RegEnumValueW(
                                h_roots,
                                v_idx,
                                Some(PWSTR(val_name.as_mut_ptr())),
                                &mut val_name_len,
                                None,
                                None,
                                Some(val_data.as_mut_ptr() as *mut u8),
                                Some(&mut val_bytes),
                            )
                            .is_err()
                            {
                                break;
                            }
                            v_idx += 1;
                            let u16_len = ((val_bytes as usize) / 2).min(val_data.len());
                            let end = val_data[..u16_len].iter().position(|&c| c == 0).unwrap_or(u16_len);
                            let p = PathBuf::from(String::from_utf16_lossy(&val_data[..end]));
                            if p.is_dir() {
                                out.push(CloudDriveInfo {
                                    name: display_name.clone(),
                                    provider,
                                    path: p,
                                    account_label: None,
                                    icon_spec: icon_spec.clone(),
                                    is_sync_root: true,
                                    is_virtual_drive: false,
                                    launch_exe: None,
                                    quota_used_bytes: None,
                                    quota_total_bytes: None,
                                });
                            }
                        }
                        let _ = RegCloseKey(h_roots);
                    }
                }
            }
            let _ = RegCloseKey(h_mgr);
        }
    }
    out
}

fn discover_google_drive_mount() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for (root, key_str) in [
        (HKEY_CURRENT_USER, "Software\\Google\\DriveFS"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Google\\DriveFS"),
    ] {
        for val_w in [w!("MountPoint"), w!("DefaultMountPoint")] {
            if let Some(s) = reg_read_sz(root, key_str, val_w) {
                let p = if s.len() == 1 {
                    PathBuf::from(format!("{s}:\\"))
                } else {
                    PathBuf::from(s)
                };
                if p.is_dir() && !out.iter().any(|e: &PathBuf| e.eq_ignore_ascii_case(&p)) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn discover_onedrive_registry_folders() -> Vec<CloudDriveInfo> {
    let mut out = Vec::new();
    if !is_onedrive_installed() {
        return out;
    }
    unsafe {
        let mut h_accounts = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\OneDrive\\Accounts"),
            Some(0),
            KEY_READ,
            &mut h_accounts,
        )
        .is_err()
        {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut sub_buf = [0u16; 128];
            let mut sub_len = sub_buf.len() as u32;
            let err = RegEnumKeyExW(
                h_accounts,
                idx,
                Some(PWSTR(sub_buf.as_mut_ptr())),
                &mut sub_len,
                None,
                None,
                None,
                None,
            );
            idx += 1;
            if err.is_err() {
                break;
            }
            let sub_name = String::from_utf16_lossy(&sub_buf[..sub_len as usize]);
            let sub_path = format!("Software\\Microsoft\\OneDrive\\Accounts\\{sub_name}");
            let Some(folder_str) = reg_read_sz(HKEY_CURRENT_USER, &sub_path, w!("UserFolder")) else {
                continue;
            };
            let user_email = reg_read_sz(HKEY_CURRENT_USER, &sub_path, w!("UserEmail"));
            let display_raw = reg_read_sz(HKEY_CURRENT_USER, &sub_path, w!("DisplayName"));
            let p = PathBuf::from(&folder_str);
            if p.is_dir() {
                let label = if let Some(dn) = display_raw.filter(|s| !s.eq_ignore_ascii_case("Personal")) {
                    format!("OneDrive - {dn}")
                } else {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("OneDrive")
                        .to_string()
                };
                out.push(CloudDriveInfo {
                    name: label,
                    provider: CloudProvider::OneDrive,
                    path: p,
                    account_label: user_email,
                    icon_spec: None,
                    is_sync_root: true,
                    is_virtual_drive: false,
                    launch_exe: None,
                    quota_used_bytes: None,
                    quota_total_bytes: None,
                });
            }
        }
        let _ = RegCloseKey(h_accounts);
    }
    out
}

fn format_recent_location(path: &Path, home: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    if let Ok(rel) = parent.strip_prefix(home) {
        let s = rel.to_string_lossy().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    parent.to_string_lossy().to_string()
}

fn scan_recent_files(places: &KnownPlaces, tags: &TagStore) -> Vec<FileEntry> {
    let _com = init_sta();
    let now = now_unix_secs();
    let mut out: Vec<FileEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Some(appdata) = std::env::var_os("APPDATA") {
        let recent_dir = PathBuf::from(appdata).join("Microsoft\\Windows\\Recent");
        if recent_dir.is_dir() {
            let mut lnks = scan_directory_raw(&recent_dir, false);
            lnks.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix));
            for lnk in lnks.into_iter().take(90) {
                if lnk.is_dir || lnk.ext != "lnk" {
                    continue;
                }
                if let Some(target) = resolve_lnk_target(&lnk.path) {
                    if !target.is_file() {
                        continue;
                    }
                    let Some(name) = target.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
                        continue;
                    };
                    if name.eq_ignore_ascii_case("desktop.ini") {
                        continue;
                    }
                    let key = target.to_string_lossy().to_ascii_lowercase();
                    if !seen.insert(key) {
                        continue;
                    }
                    let meta = std::fs::metadata(&target).ok();
                    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                    let mtime = lnk.modified_unix.max(
                        meta.and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    );
                    let ext = target
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    let kind = classify_extension(&name);
                    let display_rel = format_recent_location(&target, &places.home);
                    let tag = tags.get(&target);
                    let cloud_state = file_cloud_state(&target);
                    out.push(FileEntry {
                        name,
                        path: target,
                        display_rel,
                        is_dir: false,
                        is_hidden: false,
                        is_reparse: false,
                        size,
                        modified_unix: mtime,
                        modified_label: format_relative_time(mtime, now),
                        size_label: format_size(size),
                        kind,
                        ext,
                        tag,
                        cloud_state,
                    });
                    if out.len() >= 25 {
                        break;
                    }
                }
            }
        }
    }

    if out.len() < 25 {
        let mut fallback = Vec::new();
        let folders = [
            ("Downloads", &places.downloads),
            ("Desktop", &places.desktop),
            ("Documents", &places.documents),
            ("Pictures", &places.pictures),
            ("Music", &places.music),
            ("Videos", &places.videos),
        ];
        for (folder_label, dir) in folders {
            if !dir.is_dir() {
                continue;
            }
            for mut e in scan_directory_with_tags(dir, false, false, tags) {
                if !e.is_dir && !e.name.eq_ignore_ascii_case("desktop.ini") {
                    let key = e.path.to_string_lossy().to_ascii_lowercase();
                    if seen.insert(key) {
                        e.display_rel = folder_label.to_string();
                        fallback.push(e);
                    }
                }
            }
        }
        fallback.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix));
        for e in fallback {
            out.push(e);
            if out.len() >= 25 {
                break;
            }
        }
    }

    out.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix));
    out.truncate(25);
    out
}

fn resolve_lnk_target(lnk_path: &Path) -> Option<PathBuf> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf: IPersistFile = link.cast().ok()?;
        let wide = to_wide_null(&lnk_path.to_string_lossy());
        pf.Load(PCWSTR(wide.as_ptr()), STGM(0)).ok()?;
        let mut buf = [0u16; MAX_PATH as usize];
        let mut fd = WIN32_FIND_DATAW::default();
        if link.GetPath(&mut buf, &mut fd, SLGP_RAWPATH.0 as u32).is_err() {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
        if end == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }
}

const PKEY_STORAGE_SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 12,
};
const PKEY_ORIG_LOCATION: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 2,
};
const PKEY_DATE_DELETED: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 3,
};

pub fn enumerate_recycle_bin() -> Vec<FileEntry> {
    let _com = init_sta();
    unsafe {
        let Ok(rb_item): Result<IShellItem, _> =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
        else {
            return Vec::new();
        };
        let Ok(enum_items): Result<IEnumShellItems, _> = rb_item.BindToHandler(None, &BHID_EnumItems) else {
            return Vec::new();
        };

        let now = now_unix_secs();
        let mut entries = Vec::new();
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;

        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            if let Some(item) = batch[0].take() {
                let name = item
                    .GetDisplayName(SIGDN_NORMALDISPLAY)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let disk_path_str = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_else(|| name.clone());
                let path = PathBuf::from(&disk_path_str);
                let is_dir = path.is_dir();

                let mut orig_loc = String::new();
                let mut size = 0u64;
                let mut deleted_unix = 0u64;
                if let Ok(item2) = item.cast::<IShellItem2>() {
                    if let Ok(pw) = item2.GetString(&PKEY_ORIG_LOCATION) {
                        orig_loc = pw.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(pw.0 as *const _));
                    }
                    if let Ok(sz) = item2.GetUInt64(&PKEY_STORAGE_SIZE) {
                        size = sz;
                    }
                    if let Ok(ft) = item2.GetFileTime(&PKEY_DATE_DELETED) {
                        deleted_unix = filetime_to_unix(ft);
                    }
                }
                if size == 0 && !is_dir {
                    size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                }

                let ext = Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let kind = if is_dir { FileKind::Folder } else { classify_extension(&name) };
                entries.push(FileEntry {
                    display_rel: orig_loc,
                    name,
                    path,
                    is_dir,
                    is_hidden: false,
                    is_reparse: false,
                    size,
                    modified_unix: deleted_unix,
                    modified_label: format_relative_time(deleted_unix, now),
                    size_label: if is_dir { String::new() } else { format_size(size) },
                    kind,
                    ext,
                    tag: None,
                    cloud_state: CloudSyncState::None,
                });
            }
        }
        entries.sort_by(|a, b| b.modified_unix.cmp(&a.modified_unix));
        entries
    }
}

#[inline]
fn utf16_dir_pattern(path_w: &mut Vec<u16>) -> usize {
    let base_len = path_w.len();
    if !matches!(path_w.last().copied(), Some(92) | Some(47)) {
        path_w.push(b'\\' as u16);
    }
    let prefix_len = path_w.len();
    path_w.push(b'*' as u16);
    path_w.push(0);
    let _ = base_len;
    prefix_len
}

fn walk_utf16_dfs(
    path_w: &mut Vec<u16>,
    depth: usize,
    total_bytes: &AtomicU64,
    total_seen: &AtomicUsize,
    local_bytes: &mut u64,
    local_seen: &mut usize,
    max_entries: usize,
    gen_id: u64,
    current_gen: &AtomicU64,
    name_arena: &mut Vec<u16>,
    on_live: &mut impl FnMut(u64),
) -> Option<bool> {
    const MAX_DEPTH: usize = 64;
    if total_seen.load(Ordering::Relaxed) >= max_entries {
        return Some(true);
    }
    if current_gen.load(Ordering::Relaxed) != gen_id {
        return None;
    }

    let orig_len = path_w.len();
    let arena_base = name_arena.len();
    let prefix_len = utf16_dir_pattern(path_w);
    let mut sub_ranges: Vec<(usize, usize)> = Vec::new();
    let mut approx = false;
    let mut batch_bytes = 0u64;
    let mut batch_seen = 0usize;

    unsafe {
        let mut data = WIN32_FIND_DATAW::default();
        if let Ok(handle) = FindFirstFileExW(
            PCWSTR(path_w.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) {
            if handle != INVALID_HANDLE_VALUE {
                loop {
                    let end = data
                        .cFileName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(data.cFileName.len());
                    let name_u16 = &data.cFileName[..end];
                    let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                        || (name_u16.len() == 2
                            && name_u16[0] == b'.' as u16
                            && name_u16[1] == b'.' as u16);
                    if !is_dot {
                        batch_seen += 1;
                        let attrs = data.dwFileAttributes;
                        let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                        let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
                        if is_dir {
                            if !is_reparse && depth < MAX_DEPTH {
                                let start = name_arena.len();
                                name_arena.extend_from_slice(name_u16);
                                sub_ranges.push((start, name_arena.len()));
                            }
                        } else {
                            let sz = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                            batch_bytes = batch_bytes.saturating_add(sz);
                        }
                        if (batch_seen & 63) == 0 {
                            *local_seen = local_seen.saturating_add(batch_seen);
                            *local_bytes = local_bytes.saturating_add(batch_bytes);
                            let new_tot = total_bytes.fetch_add(batch_bytes, Ordering::Relaxed) + batch_bytes;
                            let prev_seen = total_seen.fetch_add(batch_seen, Ordering::Relaxed);
                            batch_seen = 0;
                            batch_bytes = 0;
                            if (prev_seen & 1023) < 64 {
                                if current_gen.load(Ordering::Relaxed) != gen_id {
                                    let _ = FindClose(handle);
                                    path_w.truncate(orig_len);
                                    name_arena.truncate(arena_base);
                                    return None;
                                }
                                on_live(new_tot);
                            }
                            if prev_seen + 64 >= max_entries {
                                approx = true;
                                break;
                            }
                        }
                    }
                    if FindNextFileW(handle, &mut data).is_err() {
                        break;
                    }
                }
                let _ = FindClose(handle);
            }
        }
    }

    if batch_seen > 0 || batch_bytes > 0 {
        *local_seen = local_seen.saturating_add(batch_seen);
        *local_bytes = local_bytes.saturating_add(batch_bytes);
        let new_tot = total_bytes.fetch_add(batch_bytes, Ordering::Relaxed) + batch_bytes;
        let prev_seen = total_seen.fetch_add(batch_seen, Ordering::Relaxed);
        on_live(new_tot);
        if prev_seen + batch_seen >= max_entries {
            approx = true;
        }
    }

    path_w.truncate(prefix_len);
    if !approx {
        for (s, e) in sub_ranges {
            path_w.truncate(prefix_len);
            path_w.extend_from_slice(&name_arena[s..e]);
            match walk_utf16_dfs(
                path_w,
                depth + 1,
                total_bytes,
                total_seen,
                local_bytes,
                local_seen,
                max_entries,
                gen_id,
                current_gen,
                name_arena,
                on_live,
            ) {
                Some(true) => {
                    approx = true;
                    break;
                }
                Some(false) => {}
                None => {
                    path_w.truncate(orig_len);
                    name_arena.truncate(arena_base);
                    return None;
                }
            }
        }
    }

    path_w.truncate(orig_len);
    name_arena.truncate(arena_base);
    Some(approx)
}

fn flush_fsize_updates(
    updates: &Mutex<Vec<(PathBuf, u64, bool, bool)>>,
    last_flush: &Mutex<std::time::Instant>,
    evt_tx: &Sender<FsEvent>,
    force: bool,
) {
    let should_flush = {
        let g = updates.lock();
        if g.is_empty() {
            false
        } else if force || g.len() >= 16 {
            true
        } else {
            last_flush.lock().elapsed() >= std::time::Duration::from_millis(45)
        }
    };
    if !should_flush {
        return;
    }
    let batch = {
        let mut g = updates.lock();
        if g.is_empty() {
            return;
        }
        std::mem::take(&mut *g)
    };
    *last_flush.lock() = std::time::Instant::now();
    let _ = evt_tx.send(FsEvent::FolderSizeBatchReady { updates: batch });
    post_wake();
}

fn compute_folder_size_smart(
    root: &Path,
    gen_id: u64,
    current_gen: &AtomicU64,
    workers: usize,
    updates: &Mutex<Vec<(PathBuf, u64, bool, bool)>>,
    last_flush: &Mutex<std::time::Instant>,
    evt_tx: &Sender<FsEvent>,
) -> Option<(u64, bool)> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    const MAX_ENTRIES: usize = 500_000;
    if current_gen.load(Ordering::Relaxed) != gen_id {
        return None;
    }

    let mut path_w: Vec<u16> = root.as_os_str().encode_wide().collect();
    let prefix_len = utf16_dir_pattern(&mut path_w);
    let mut direct_bytes = 0u64;
    let mut direct_seen = 0usize;
    let mut approx = false;
    let mut subdirs: Vec<(PathBuf, Vec<u16>)> = Vec::new();

    unsafe {
        let mut data = WIN32_FIND_DATAW::default();
        let Ok(handle) = FindFirstFileExW(
            PCWSTR(path_w.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) else {
            return Some((0, false));
        };
        if handle == INVALID_HANDLE_VALUE {
            return Some((0, false));
        }
        loop {
            let end = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name_u16 = &data.cFileName[..end];
            let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                || (name_u16.len() == 2
                    && name_u16[0] == b'.' as u16
                    && name_u16[1] == b'.' as u16);
            if !is_dot {
                direct_seen += 1;
                if (direct_seen & 255) == 0 && current_gen.load(Ordering::Relaxed) != gen_id {
                    let _ = FindClose(handle);
                    return None;
                }
                let attrs = data.dwFileAttributes;
                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                let is_reparse = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;
                if is_dir {
                    if !is_reparse {
                        let mut sub_w = Vec::with_capacity(prefix_len + name_u16.len());
                        sub_w.extend_from_slice(&path_w[..prefix_len]);
                        sub_w.extend_from_slice(name_u16);
                        let sub_os = OsString::from_wide(name_u16);
                        subdirs.push((root.join(sub_os), sub_w));
                    }
                } else {
                    direct_bytes = direct_bytes
                        .saturating_add(((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64));
                }
                if direct_seen >= MAX_ENTRIES {
                    approx = true;
                    break;
                }
            }
            if FindNextFileW(handle, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
    }

    if subdirs.is_empty() || approx {
        updates.lock().push((root.to_path_buf(), direct_bytes, approx, true));
        flush_fsize_updates(updates, last_flush, evt_tx, false);
        return Some((direct_bytes, approx));
    }

    let total_bytes = AtomicU64::new(direct_bytes);
    let total_seen = AtomicUsize::new(direct_seen);
    let approx_flag = AtomicBool::new(false);
    let cancelled = AtomicBool::new(false);
    let last_live = Mutex::new(std::time::Instant::now());

    let push_live = |running_bytes: u64| {
        if let Some(mut ts) = last_live.try_lock() {
            if ts.elapsed() >= std::time::Duration::from_millis(100) {
                *ts = std::time::Instant::now();
                drop(ts);
                updates.lock().push((root.to_path_buf(), running_bytes, true, false));
                flush_fsize_updates(updates, last_flush, evt_tx, true);
            }
        }
    };

    let n_threads = if workers > 1 {
        subdirs.len().min(workers)
    } else {
        1
    };

    if n_threads <= 1 {
        let mut arena = Vec::with_capacity(1024);
        let mut live_fn = |rb: u64| push_live(rb);
        for (sub_path, mut sub_w) in subdirs {
            if current_gen.load(Ordering::Relaxed) != gen_id {
                return None;
            }
            let mut sub_bytes = 0u64;
            let mut sub_seen = 0usize;
            match walk_utf16_dfs(
                &mut sub_w,
                1,
                &total_bytes,
                &total_seen,
                &mut sub_bytes,
                &mut sub_seen,
                MAX_ENTRIES,
                gen_id,
                current_gen,
                &mut arena,
                &mut live_fn,
            ) {
                Some(sub_approx) => {
                    updates.lock().push((sub_path, sub_bytes, sub_approx, true));
                    flush_fsize_updates(updates, last_flush, evt_tx, false);
                    if sub_approx {
                        approx_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                }
                None => return None,
            }
        }
    } else {
        let next_idx = AtomicUsize::new(0);
        let subdirs_ref = &subdirs;
        thread::scope(|s| {
            for _ in 0..n_threads {
                s.spawn(|| {
                    let mut arena = Vec::with_capacity(1024);
                    let mut scratch_w = Vec::with_capacity(512);
                    let mut live_fn = |rb: u64| push_live(rb);
                    loop {
                        if cancelled.load(Ordering::Relaxed)
                            || approx_flag.load(Ordering::Relaxed)
                            || current_gen.load(Ordering::Relaxed) != gen_id
                        {
                            break;
                        }
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        let Some((sub_path, sub_w)) = subdirs_ref.get(idx) else {
                            break;
                        };
                        scratch_w.clear();
                        scratch_w.extend_from_slice(sub_w);
                        let mut sub_bytes = 0u64;
                        let mut sub_seen = 0usize;
                        match walk_utf16_dfs(
                            &mut scratch_w,
                            1,
                            &total_bytes,
                            &total_seen,
                            &mut sub_bytes,
                            &mut sub_seen,
                            MAX_ENTRIES,
                            gen_id,
                            current_gen,
                            &mut arena,
                            &mut live_fn,
                        ) {
                            Some(sub_approx) => {
                                updates
                                    .lock()
                                    .push((sub_path.clone(), sub_bytes, sub_approx, true));
                                flush_fsize_updates(updates, last_flush, evt_tx, false);
                                if sub_approx {
                                    approx_flag.store(true, Ordering::Relaxed);
                                }
                            }
                            None => {
                                cancelled.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                });
            }
        });
    }

    if cancelled.load(Ordering::Relaxed) || current_gen.load(Ordering::Relaxed) != gen_id {
        return None;
    }
    let final_total = total_bytes.load(Ordering::Relaxed);
    let final_approx = approx_flag.load(Ordering::Relaxed)
        || total_seen.load(Ordering::Relaxed) >= MAX_ENTRIES;
    updates.lock().push((root.to_path_buf(), final_total, final_approx, true));
    flush_fsize_updates(updates, last_flush, evt_tx, false);
    Some((final_total, final_approx))
}

fn run_folder_size_coordinator(
    fsize_rx: Receiver<FolderSizeCmd>,
    evt_tx: Sender<FsEvent>,
    ui_gen_atom: Arc<AtomicU64>,
    cloud_gen_atom: Arc<AtomicU64>,
) {
    let mut ui_queue: VecDeque<PathBuf> = VecDeque::new();
    let mut ui_seen: HashSet<PathBuf> = HashSet::new();
    let mut ui_gen: u64 = 0;

    let mut cloud_queue: VecDeque<PathBuf> = VecDeque::new();
    let mut cloud_seen: HashSet<PathBuf> = HashSet::new();
    let mut cloud_gen: u64 = 0;

    let updates = Mutex::new(Vec::<(PathBuf, u64, bool, bool)>::with_capacity(32));
    let last_flush = Mutex::new(std::time::Instant::now());

    let apply_cmd = |cmd: FolderSizeCmd,
                     ui_queue: &mut VecDeque<PathBuf>,
                     ui_seen: &mut HashSet<PathBuf>,
                     ui_gen: &mut u64,
                     cloud_queue: &mut VecDeque<PathBuf>,
                     cloud_seen: &mut HashSet<PathBuf>,
                     cloud_gen: &mut u64| {
        match cmd {
            FolderSizeCmd::Replace { gen_id, folders } => {
                *ui_gen = gen_id;
                ui_queue.clear();
                ui_seen.clear();
                for d in folders {
                    if ui_seen.insert(d.clone()) {
                        ui_queue.push_back(d);
                    }
                }
            }
            FolderSizeCmd::Append { gen_id, folders } => {
                if *ui_gen == 0 || *ui_gen == gen_id {
                    *ui_gen = gen_id;
                    if ui_seen.len() > 16_384 {
                        ui_seen.clear();
                        for q in ui_queue.iter() {
                            ui_seen.insert(q.clone());
                        }
                    }
                    for d in folders {
                        if ui_seen.insert(d.clone()) {
                            ui_queue.push_back(d);
                        }
                    }
                }
            }
            FolderSizeCmd::Cloud { gen_id, folders } => {
                *cloud_gen = gen_id;
                cloud_queue.clear();
                cloud_seen.clear();
                if folders.len() <= 16_384 {
                    for d in folders {
                        if cloud_seen.insert(d.clone()) {
                            cloud_queue.push_back(d);
                        }
                    }
                } else {
                    for d in folders {
                        cloud_queue.push_back(d);
                    }
                }
            }
        }
    };

    loop {
        if ui_queue.is_empty() && cloud_queue.is_empty() {
            flush_fsize_updates(&updates, &last_flush, &evt_tx, true);
            let Ok(first) = fsize_rx.recv() else {
                break;
            };
            apply_cmd(
                first,
                &mut ui_queue,
                &mut ui_seen,
                &mut ui_gen,
                &mut cloud_queue,
                &mut cloud_seen,
                &mut cloud_gen,
            );
        }
        while let Ok(newer) = fsize_rx.try_recv() {
            apply_cmd(
                newer,
                &mut ui_queue,
                &mut ui_seen,
                &mut ui_gen,
                &mut cloud_queue,
                &mut cloud_seen,
                &mut cloud_gen,
            );
        }

        let (is_ui, batch_gen, gen_atom) = if !ui_queue.is_empty() {
            (true, ui_gen, ui_gen_atom.as_ref())
        } else if !cloud_queue.is_empty() {
            (false, cloud_gen, cloud_gen_atom.as_ref())
        } else {
            continue;
        };

        if gen_atom.load(Ordering::Relaxed) != batch_gen {
            if is_ui {
                ui_queue.clear();
                ui_seen.clear();
            } else {
                cloud_queue.clear();
                cloud_seen.clear();
            }
            continue;
        }

        let (first_dir, q_len) = if is_ui {
            (ui_queue.front().cloned(), ui_queue.len())
        } else {
            (cloud_queue.front().cloned(), cloud_queue.len())
        };
        let Some(first_dir) = first_dir else {
            continue;
        };
        let workers = transfer::folder_scan_workers_for(&first_dir);

        if q_len == 1 || workers <= 1 {
            loop {
                while let Ok(newer) = fsize_rx.try_recv() {
                    apply_cmd(
                        newer,
                        &mut ui_queue,
                        &mut ui_seen,
                        &mut ui_gen,
                        &mut cloud_queue,
                        &mut cloud_seen,
                        &mut cloud_gen,
                    );
                }
                if gen_atom.load(Ordering::Relaxed) != batch_gen {
                    break;
                }
                let next_dir = if is_ui {
                    ui_queue.pop_front()
                } else {
                    cloud_queue.pop_front()
                };
                let Some(dir) = next_dir else {
                    break;
                };
                if compute_folder_size_smart(
                    &dir,
                    batch_gen,
                    gen_atom,
                    workers,
                    &updates,
                    &last_flush,
                    &evt_tx,
                )
                .is_none()
                {
                    break;
                }
            }
            flush_fsize_updates(&updates, &last_flush, &evt_tx, true);
            continue;
        }

        let shared_ui = Mutex::new((
            std::mem::take(&mut ui_queue),
            std::mem::take(&mut ui_seen),
        ));
        let shared_cloud = Mutex::new((
            std::mem::take(&mut cloud_queue),
            std::mem::take(&mut cloud_seen),
        ));
        let ui_gen_mut = Mutex::new(ui_gen);
        let cloud_gen_mut = Mutex::new(cloud_gen);
        let outer_workers = workers.min(4).min(q_len);
        let sub_workers = if outer_workers <= 2 { 2 } else { 1 };

        thread::scope(|s| {
            for _ in 0..outer_workers {
                s.spawn(|| loop {
                    while let Ok(newer) = fsize_rx.try_recv() {
                        match newer {
                            FolderSizeCmd::Replace { gen_id, folders } => {
                                *ui_gen_mut.lock() = gen_id;
                                let mut g = shared_ui.lock();
                                g.0.clear();
                                g.1.clear();
                                for d in folders {
                                    if g.1.insert(d.clone()) {
                                        g.0.push_back(d);
                                    }
                                }
                            }
                            FolderSizeCmd::Append { gen_id, folders } => {
                                let cur_g = *ui_gen_mut.lock();
                                if cur_g == 0 || cur_g == gen_id {
                                    *ui_gen_mut.lock() = gen_id;
                                    let mut g = shared_ui.lock();
                                    if g.1.len() > 16_384 {
                                        let mut keep = HashSet::with_capacity(g.0.len());
                                        for q in &g.0 {
                                            keep.insert(q.clone());
                                        }
                                        g.1 = keep;
                                    }
                                    for d in folders {
                                        if g.1.insert(d.clone()) {
                                            g.0.push_back(d);
                                        }
                                    }
                                }
                            }
                            FolderSizeCmd::Cloud { gen_id, folders } => {
                                *cloud_gen_mut.lock() = gen_id;
                                let mut g = shared_cloud.lock();
                                g.0.clear();
                                g.1.clear();
                                for d in folders {
                                    if g.1.insert(d.clone()) {
                                        g.0.push_back(d);
                                    }
                                }
                            }
                        }
                    }
                    if gen_atom.load(Ordering::Relaxed) != batch_gen {
                        break;
                    }
                    let next_dir = if is_ui {
                        shared_ui.lock().0.pop_front()
                    } else {
                        shared_cloud.lock().0.pop_front()
                    };
                    let Some(dir) = next_dir else {
                        break;
                    };
                    if compute_folder_size_smart(
                        &dir,
                        batch_gen,
                        gen_atom,
                        sub_workers,
                        &updates,
                        &last_flush,
                        &evt_tx,
                    )
                    .is_none()
                    {
                        break;
                    }
                });
            }
        });

        ui_gen = ui_gen_mut.into_inner();
        cloud_gen = cloud_gen_mut.into_inner();
        let (uq, us) = shared_ui.into_inner();
        ui_queue = uq;
        ui_seen = us;
        if ui_seen.len() > 16_384 {
            ui_seen.clear();
            for q in &ui_queue {
                ui_seen.insert(q.clone());
            }
        }
        let (cq, cs) = shared_cloud.into_inner();
        cloud_queue = cq;
        cloud_seen = cs;
        if cloud_seen.len() > 16_384 {
            cloud_seen.clear();
            for q in &cloud_queue {
                cloud_seen.insert(q.clone());
            }
        }
        flush_fsize_updates(&updates, &last_flush, &evt_tx, true);
    }
}

fn dir_has_any_child_win32(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if !matches!(wide.last().copied(), Some(92) | Some(47)) {
        wide.push(b'\\' as u16);
    }
    wide.push(b'*' as u16);
    wide.push(0);
    unsafe {
        let mut data = WIN32_FIND_DATAW::default();
        let Ok(handle) = FindFirstFileExW(
            PCWSTR(wide.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) else {
            return false;
        };
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut found = false;
        loop {
            let end = data
                .cFileName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.cFileName.len());
            let name_u16 = &data.cFileName[..end];
            let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                || (name_u16.len() == 2
                    && name_u16[0] == b'.' as u16
                    && name_u16[1] == b'.' as u16);
            if !is_dot {
                found = true;
                break;
            }
            if FindNextFileW(handle, &mut data).is_err() {
                break;
            }
        }
        let _ = FindClose(handle);
        found
    }
}

fn build_preview(path: &Path, is_dir: bool, kind: FileKind) -> QuickPreviewData {
    use std::os::windows::ffi::OsStrExt;
    if is_dir {
        let mut item_count = 0usize;
        let mut folder_count = 0usize;
        let mut file_count = 0usize;
        let mut direct_bytes = 0u64;
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if !matches!(wide.last().copied(), Some(92) | Some(47)) {
            wide.push(b'\\' as u16);
        }
        wide.push(b'*' as u16);
        wide.push(0);
        unsafe {
            let mut data = WIN32_FIND_DATAW::default();
            if let Ok(handle) = FindFirstFileExW(
                PCWSTR(wide.as_ptr()),
                FindExInfoBasic,
                &mut data as *mut _ as *mut _,
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            ) {
                if handle != INVALID_HANDLE_VALUE {
                    loop {
                        let end = data
                            .cFileName
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(data.cFileName.len());
                        let name_u16 = &data.cFileName[..end];
                        let is_dot = (name_u16.len() == 1 && name_u16[0] == b'.' as u16)
                            || (name_u16.len() == 2
                                && name_u16[0] == b'.' as u16
                                && name_u16[1] == b'.' as u16);
                        if !is_dot {
                            item_count += 1;
                            if (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
                                folder_count += 1;
                            } else {
                                file_count += 1;
                                direct_bytes = direct_bytes.saturating_add(
                                    ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64),
                                );
                            }
                            if item_count >= 2000 {
                                break;
                            }
                        }
                        if FindNextFileW(handle, &mut data).is_err() {
                            break;
                        }
                    }
                    let _ = FindClose(handle);
                }
            }
        }
        return QuickPreviewData::Folder {
            path: path.to_path_buf(),
            item_count,
            folder_count,
            file_count,
            direct_bytes,
        };
    }

    let wide = to_wide_null(&path.to_string_lossy());
    let mut fad = WIN32_FILE_ATTRIBUTE_DATA::default();
    let (size_bytes, cloud_state) = unsafe {
        if GetFileAttributesExW(
            PCWSTR(wide.as_ptr()),
            GetFileExInfoStandard,
            &mut fad as *mut _ as *mut _,
        )
        .is_ok()
        {
            let sz = ((fad.nFileSizeHigh as u64) << 32) | (fad.nFileSizeLow as u64);
            (sz, CloudSyncState::from_attrs(fad.dwFileAttributes))
        } else {
            (0, CloudSyncState::None)
        }
    };
    if cloud_state == CloudSyncState::OnlineOnly {
        return QuickPreviewData::CloudOnlineOnly {
            path: path.to_path_buf(),
            size_bytes,
            kind,
        };
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "svg" && size_bytes <= 1024 * 1024 {
        if let Ok(svg_bytes) = std::fs::read(path) {
            if !svg_bytes.is_empty() {
                return QuickPreviewData::Svg {
                    path: path.to_path_buf(),
                    size_bytes,
                    svg_bytes,
                };
            }
        }
    }

    if ext == "gif" {
        let _com = init_sta();
        if let Some((frames, width, height)) = crate::gfx::decode_animated_gif_from_path(path, 512, 72) {
            if frames.len() > 1 {
                return QuickPreviewData::AnimatedGif {
                    path: path.to_path_buf(),
                    size_bytes,
                    frames,
                    width,
                    height,
                };
            }
        }
    }

    if kind == FileKind::Image {
        let decoded = crate::gfx::Renderer::decode_image_bgra_from_path(path, 512).map(Arc::new);
        return QuickPreviewData::Image {
            path: path.to_path_buf(),
            size_bytes,
            decoded,
        };
    }

    if matches!(ext.as_str(), "ttf" | "otf" | "ttc") && size_bytes <= 8 * 1024 * 1024 {
        if let Ok(font_bytes) = std::fs::read(path) {
            if !font_bytes.is_empty() {
                let fallback = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Font");
                let font_label = extract_font_label(&font_bytes, fallback);
                return QuickPreviewData::Font {
                    path: path.to_path_buf(),
                    size_bytes,
                    font_bytes,
                    font_label,
                };
            }
        }
    }

    if ext == "docx" {
        if let Some(text) = inflate::extract_docx_text(path, 32768) {
            let truncated = text.chars().count() >= 32768;
            let lines: Vec<String> = text.lines().take(120).map(|l| l.to_string()).collect();
            return QuickPreviewData::Text {
                path: path.to_path_buf(),
                lines,
                total_bytes: size_bytes,
                truncated,
            };
        }
    }

    if ext == "xlsx" {
        if let Some(text) = inflate::extract_xlsx_text(path, 200) {
            let lines: Vec<String> = text.lines().take(200).map(|l| l.to_string()).collect();
            let truncated = lines.len() >= 200;
            return QuickPreviewData::Text {
                path: path.to_path_buf(),
                lines,
                total_bytes: size_bytes,
                truncated,
            };
        }
    }

    if ext == "zip" {
        if let Some(entries) = hash::inspect_zip(path, 80) {
            return QuickPreviewData::Archive {
                path: path.to_path_buf(),
                entries,
                total_bytes: size_bytes,
            };
        }
    }

    if matches!(
        ext.as_str(),
        "7z" | "rar" | "tar" | "tgz" | "txz" | "tzst" | "tbz2" | "iso" | "gz" | "xz" | "zst"
            | "bz2" | "cab" | "wim"
    ) || kind == FileKind::Archive
    {
        if let Ok(tree) = archive::list_archive_tree(path) {
            let entries: Vec<hash::ZipEntryInfo> = tree
                .into_iter()
                .take(80)
                .map(|e| hash::ZipEntryInfo {
                    name: e.rel_path,
                    uncomp_size: e.size,
                    is_dir: e.is_dir,
                    modified_unix: e.modified_unix,
                })
                .collect();
            return QuickPreviewData::Archive {
                path: path.to_path_buf(),
                entries,
                total_bytes: size_bytes,
            };
        }
    }

    if matches!(kind, FileKind::Audio | FileKind::Video) {
        let (duration_ms, width, height, bitrate_bps) = query_media_metadata(path);
        return QuickPreviewData::Media {
            path: path.to_path_buf(),
            size_bytes,
            kind,
            duration_ms,
            width,
            height,
            bitrate_bps,
        };
    }

    if matches!(kind, FileKind::Code | FileKind::Document | FileKind::Sheet | FileKind::File) {
        if let Ok(mut file) = std::fs::File::open(path) {
            use std::io::Read;
            let mut buf = vec![0u8; 32 * 1024];
            let mut total_read = 0usize;
            while total_read < buf.len() {
                match file.read(&mut buf[total_read..]) {
                    Ok(0) => break,
                    Ok(n) => total_read += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            if total_read > 0 || size_bytes == 0 {
                buf.truncate(total_read);
                let looks_binary = buf.iter().take(512).any(|&b| b == 0);
                if !looks_binary {
                    let text = String::from_utf8_lossy(&buf);
                    let lines: Vec<String> = text.lines().take(120).map(|l| l.to_string()).collect();
                    return QuickPreviewData::Text {
                        path: path.to_path_buf(),
                        lines,
                        total_bytes: size_bytes,
                        truncated: size_bytes > total_read as u64,
                    };
                }
            }
        }
    }

    QuickPreviewData::Binary {
        path: path.to_path_buf(),
        size_bytes,
        kind,
    }
}

pub fn read_hex_preview(path: &Path, max_bytes: usize) -> QuickPreviewData {
    use std::io::Read;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let kind = classify_extension(name);
    let cap = max_bytes.min(64 * 1024);
    let Ok(mut file) = std::fs::File::open(path) else {
        return QuickPreviewData::Hex {
            path: path.to_path_buf(),
            size_bytes: 0,
            kind,
            bytes: Vec::new(),
        };
    };
    let size_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut bytes = vec![0u8; cap];
    let mut read_total = 0usize;
    while read_total < cap {
        match file.read(&mut bytes[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    bytes.truncate(read_total);
    QuickPreviewData::Hex {
        path: path.to_path_buf(),
        size_bytes,
        kind,
        bytes,
    }
}

fn extract_font_label(font_bytes: &[u8], fallback: &str) -> String {
    let be_u16 = |b: &[u8], off: usize| -> Option<u16> {
        let s = b.get(off..off.checked_add(2)?)?;
        Some(u16::from_be_bytes([s[0], s[1]]))
    };
    let be_u32 = |b: &[u8], off: usize| -> Option<u32> {
        let s = b.get(off..off.checked_add(4)?)?;
        Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    };
    let sfnt_off = if font_bytes.get(0..4) == Some(b"ttcf") {
        let count = be_u32(font_bytes, 8).unwrap_or(0);
        if count > 0 {
            be_u32(font_bytes, 12).unwrap_or(0) as usize
        } else {
            0
        }
    } else {
        0
    };
    if let Some(num_tables) = be_u16(font_bytes, sfnt_off.saturating_add(4)) {
        let dir_start = sfnt_off.saturating_add(12);
        let mut name_range: Option<(usize, usize)> = None;
        for i in 0..(num_tables as usize).min(128) {
            let rec = dir_start.saturating_add(i * 16);
            if font_bytes.get(rec..rec + 4) == Some(b"name") {
                if let (Some(off), Some(len)) = (be_u32(font_bytes, rec + 8), be_u32(font_bytes, rec + 12)) {
                    name_range = Some((off as usize, len as usize));
                }
                break;
            }
        }
        if let Some((noff, nlen)) = name_range {
            if let Some(tbl) = font_bytes.get(noff..noff.saturating_add(nlen)) {
                let count = be_u16(tbl, 2).unwrap_or(0) as usize;
                let str_storage = be_u16(tbl, 4).unwrap_or(0) as usize;
                let mut best_family: Option<String> = None;
                for i in 0..count.min(256) {
                    let rec = 6 + i * 12;
                    let (Some(plat), Some(name_id), Some(len), Some(soff)) = (
                        be_u16(tbl, rec),
                        be_u16(tbl, rec + 6),
                        be_u16(tbl, rec + 8),
                        be_u16(tbl, rec + 10),
                    ) else {
                        break;
                    };
                    if name_id != 4 && name_id != 1 {
                        continue;
                    }
                    let start = str_storage.saturating_add(soff as usize);
                    let Some(raw) = tbl.get(start..start.saturating_add(len as usize)) else {
                        continue;
                    };
                    let decoded = if plat == 3 || plat == 0 {
                        let u16s: Vec<u16> = raw
                            .chunks_exact(2)
                            .map(|c| u16::from_be_bytes([c[0], c[1]]))
                            .collect();
                        String::from_utf16_lossy(&u16s)
                    } else if plat == 1 {
                        String::from_utf8_lossy(raw).into_owned()
                    } else {
                        continue;
                    };
                    let cleaned = decoded.trim().trim_matches('\0').to_string();
                    if !cleaned.is_empty() {
                        if name_id == 4 {
                            return cleaned;
                        }
                        if best_family.is_none() {
                            best_family = Some(cleaned);
                        }
                    }
                }
                if let Some(fam) = best_family {
                    return fam;
                }
            }
        }
    }
    if fallback.is_empty() {
        "Font".to_string()
    } else {
        fallback.to_string()
    }
}

fn query_media_metadata(path: &Path) -> (Option<u64>, Option<u32>, Option<u32>, Option<u32>) {
    let _com = init_sta();
    let wide = to_wide_null(&path.to_string_lossy());
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
        else {
            return (None, None, None, None);
        };
        let Ok(item2) = item.cast::<IShellItem2>() else {
            return (None, None, None, None);
        };
        let duration_ms = item2
            .GetUInt64(&PKEY_Media_Duration)
            .ok()
            .filter(|&v| v > 0)
            .map(|v| v / 10_000);
        let width = item2
            .GetUInt32(&PKEY_Video_FrameWidth)
            .ok()
            .filter(|&v| v > 0);
        let height = item2
            .GetUInt32(&PKEY_Video_FrameHeight)
            .ok()
            .filter(|&v| v > 0);
        let bitrate_bps = item2
            .GetUInt32(&PKEY_Audio_EncodingBitrate)
            .ok()
            .filter(|&v| v > 0);
        (duration_ms, width, height, bitrate_bps)
    }
}

pub fn render_pdf_page(path: &Path, page_idx: u32) -> Option<(u32, u32, Vec<u8>)> {
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            );
        }
        let res = open_pdf_doc_winrt(&p).and_then(|(doc, page_count, _, _)| {
            let actual = page_idx.min(page_count - 1);
            render_pdf_doc_page(&doc, actual).map(|b| (actual, page_count, b))
        });
        unsafe {
            windows::Win32::System::WinRT::RoUninitialize();
        }
        res
    })
    .join()
    .ok()
    .flatten()
}

fn open_pdf_doc_winrt(path: &Path) -> Option<(windows::Data::Pdf::PdfDocument, u32, u32, Vec<f32>)> {
    use windows::Data::Pdf::PdfDocument;
    use windows::Storage::StorageFile;
    use windows::core::HSTRING;

    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let path_str = path.to_string_lossy();
    let hpath = HSTRING::from(path_str.as_ref());
    let file = StorageFile::GetFileFromPathAsync(&hpath).ok()?.get().ok()?;
    let doc = PdfDocument::LoadFromFileAsync(&file).ok()?.get().ok()?;
    let page_count = doc.PageCount().ok()?;
    if page_count == 0 {
        return None;
    }

    let is_very_large = size_bytes > 25 * 1024 * 1024 || page_count > 50;
    let preview_limit = if is_very_large { page_count.min(5) } else { page_count };

    let mut aspects = Vec::with_capacity(preview_limit as usize);
    let sample_n = preview_limit.min(32);
    let mut default_aspect = 0.77_f32;
    for i in 0..sample_n {
        let asp = doc
            .GetPage(i)
            .ok()
            .and_then(|p| p.Size().ok())
            .map(|sz| (sz.Width / sz.Height.max(1.0)).clamp(0.3, 3.0))
            .unwrap_or(default_aspect);
        if i == 0 {
            default_aspect = asp;
        }
        aspects.push(asp);
    }
    while aspects.len() < preview_limit as usize {
        aspects.push(default_aspect);
    }
    Some((doc, page_count, preview_limit, aspects))
}

fn render_pdf_doc_page(doc: &windows::Data::Pdf::PdfDocument, page_idx: u32) -> Option<Vec<u8>> {
    use windows::Data::Pdf::PdfPageRenderOptions;
    use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};

    let page = doc.GetPage(page_idx).ok()?;
    let sz = page.Size().ok()?;
    let scale = (560.0 / sz.Width.max(1.0)).min(780.0 / sz.Height.max(1.0)).clamp(0.5, 2.5);
    let dst_w = (sz.Width * scale).round().max(32.0) as u32;
    let dst_h = (sz.Height * scale).round().max(32.0) as u32;

    let opts = PdfPageRenderOptions::new().ok()?;
    opts.SetDestinationWidth(dst_w).ok()?;
    opts.SetDestinationHeight(dst_h).ok()?;

    let stream = InMemoryRandomAccessStream::new().ok()?;
    page.RenderWithOptionsToStreamAsync(&stream, &opts).ok()?.get().ok()?;
    let size = stream.Size().ok()? as usize;
    if size == 0 || size > 32 * 1024 * 1024 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;
    let mut buf = vec![0u8; size];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

pub fn has_broken_desktop_ini_icon(dir: &Path) -> bool {
    if dir.parent().is_none() {
        return false;
    }
    let dir_w = to_wide_null(&dir.to_string_lossy());
    let dir_attrs = unsafe { GetFileAttributesW(PCWSTR(dir_w.as_ptr())) };
    if dir_attrs == INVALID_FILE_ATTRIBUTES
        || (dir_attrs & (FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_SYSTEM.0)) == 0
    {
        return false;
    }
    let ini = dir.join("desktop.ini");
    let ini_w = to_wide_null(&ini.to_string_lossy());
    let ini_attrs = unsafe { GetFileAttributesW(PCWSTR(ini_w.as_ptr())) };
    if ini_attrs == INVALID_FILE_ATTRIBUTES
        || CloudSyncState::from_attrs(ini_attrs) == CloudSyncState::OnlineOnly
    {
        return false;
    }
    let Ok(bytes) = std::fs::read(&ini) else {
        return false;
    };
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    for line in text.lines() {
        let trimmed = line.trim();
        let val = trimmed
            .split_once('=')
            .filter(|(k, _)| k.trim().eq_ignore_ascii_case("IconResource") || k.trim().eq_ignore_ascii_case("IconFile"))
            .map(|(_, v)| v.trim());
        if let Some(raw) = val {
            let without_idx = raw.rsplit_once(',').map(|(p, _)| p).unwrap_or(raw).trim().trim_matches('"');
            if without_idx.is_empty() {
                continue;
            }
            let expanded = expand_env_vars(without_idx);
            let p = Path::new(&expanded);
            let resolved = if p.is_absolute() { p.to_path_buf() } else { dir.join(p) };
            if !resolved.exists() {
                return true;
            }
        }
    }
    false
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Some(val) = std::env::var_os(var_name) {
                    out.push_str(&val.to_string_lossy());
                } else {
                    out.push('%');
                    out.push_str(var_name);
                    out.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            out.push_str(after);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

pub fn folder_has_custom_icon(dir: &Path) -> bool {
    if dir.parent().is_none() {
        return false;
    }
    let dir_w = to_wide_null(&dir.to_string_lossy());
    let dir_attrs = unsafe { GetFileAttributesW(PCWSTR(dir_w.as_ptr())) };
    if dir_attrs == INVALID_FILE_ATTRIBUTES
        || (dir_attrs & (FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_SYSTEM.0)) == 0
    {
        return false;
    }
    dir.join("desktop.ini").exists() && !has_broken_desktop_ini_icon(dir)
}

type IconIndexKey = (i32, u8);
type CachedBgra = (u32, u32, Arc<[u8]>);

fn icon_index_cache() -> &'static RwLock<HashMap<IconIndexKey, CachedBgra>> {
    static CACHE: OnceLock<RwLock<HashMap<IconIndexKey, CachedBgra>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

struct ThreadImageLists {
    xl: Option<IImageList>,
    jumbo: Option<IImageList>,
}

thread_local! {
    static THREAD_IMGLISTS: std::cell::RefCell<Option<ThreadImageLists>> =
        const { std::cell::RefCell::new(None) };
}

fn clear_thread_imglists() {
    let _ = THREAD_IMGLISTS.try_with(|cell| {
        if let Ok(mut b) = cell.try_borrow_mut() {
            *b = None;
        }
    });
}

fn with_thread_imglists<R>(
    f: impl FnOnce(Option<&IImageList>, Option<&IImageList>) -> Option<R>,
) -> Option<R> {
    THREAD_IMGLISTS.with(|cell| {
        if cell.borrow().is_none() {
            let (xl, jumbo) = unsafe {
                (
                    SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32).ok(),
                    SHGetImageList::<IImageList>(SHIL_JUMBO as i32).ok(),
                )
            };
            *cell.borrow_mut() = Some(ThreadImageLists { xl, jumbo });
        }
        let borrow = cell.borrow();
        let lists = borrow.as_ref()?;
        f(lists.xl.as_ref(), lists.jumbo.as_ref())
    })
}

fn icon_tier_for_size(size_px: i32) -> u8 {
    if size_px >= 64 {
        2
    } else if size_px >= 40 {
        1
    } else {
        0
    }
}

fn decode_and_destroy_hicon(hicon: HICON) -> Option<CachedBgra> {
    if hicon.is_invalid() {
        return None;
    }
    let decoded = crate::gfx::decode_hicon_to_bgra(hicon);
    unsafe {
        let _ = DestroyIcon(hicon);
    }
    decoded.map(|(w, h, px)| (w, h, Arc::from(px)))
}

fn decode_and_delete_hbitmap(hbmp: HBITMAP) -> Option<CachedBgra> {
    if hbmp.0.is_null() {
        return None;
    }
    let decoded = crate::gfx::decode_hbitmap_to_bgra(hbmp);
    unsafe {
        let _ = DeleteObject(hbmp.into());
    }
    decoded.map(|(w, h, px)| (w, h, Arc::from(px)))
}

fn lookup_or_cache_iicon(
    sys_idx: i32,
    tier: u8,
    produce: impl FnOnce() -> Option<CachedBgra>,
) -> Option<CachedBgra> {
    if sys_idx >= 0 {
        if let Some(hit) = icon_index_cache().read().get(&(sys_idx, tier)) {
            return Some(hit.clone());
        }
    }
    let produced = produce()?;
    if sys_idx >= 0 {
        let mut guard = icon_index_cache().write();
        if let Some(hit) = guard.get(&(sys_idx, tier)) {
            return Some(hit.clone());
        }
        if guard.len() < 4096 {
            guard.insert((sys_idx, tier), produced.clone());
        }
    }
    Some(produced)
}

fn bgra_payload((width, height, pixels): CachedBgra) -> IconPayload {
    IconPayload::Bgra {
        width,
        height,
        pixels,
    }
}

fn extract_sys_image_list_bgra(sys_idx: i32, size_px: i32) -> Option<CachedBgra> {
    if sys_idx < 0 {
        return None;
    }
    let tier = icon_tier_for_size(size_px);
    if tier == 0 {
        return None;
    }
    lookup_or_cache_iicon(sys_idx, tier, || {
        with_thread_imglists(|xl, jumbo| unsafe {
            if tier >= 2 {
                if let Some(list) = jumbo {
                    if let Ok(hicon) = list.GetIcon(sys_idx, ILD_TRANSPARENT.0) {
                        if let Some(bgra) = decode_and_destroy_hicon(hicon) {
                            return Some(bgra);
                        }
                    }
                }
            }
            if let Some(list) = xl {
                if let Ok(hicon) = list.GetIcon(sys_idx, ILD_TRANSPARENT.0) {
                    if let Some(bgra) = decode_and_destroy_hicon(hicon) {
                        return Some(bgra);
                    }
                }
            }
            None
        })
    })
}

fn query_ext_bgra(ext: &str, size_px: i32) -> Option<CachedBgra> {
    let dummy = if ext.is_empty() {
        "file".to_string()
    } else {
        format!("file.{ext}")
    };
    let wide = to_wide_null(&dummy);
    let tier = icon_tier_for_size(size_px);
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        );
        let sys_idx = if res != 0 { sfi.iIcon } else { -1 };
        if tier >= 1 && sys_idx >= 0 {
            if let Some(bgra) = extract_sys_image_list_bgra(sys_idx, size_px) {
                return Some(bgra);
            }
        }
        lookup_or_cache_iicon(sys_idx, 0, || {
            let mut sfi_icon = SHFILEINFOW::default();
            let icon_res = SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut sfi_icon),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            );
            if icon_res != 0 {
                decode_and_destroy_hicon(sfi_icon.hIcon)
            } else {
                None
            }
        })
    }
}

fn query_folder_bgra(size_px: i32, stuffed: bool) -> Option<CachedBgra> {
    if stuffed {
        if let Some(bgra) = query_stock_bgra(SIID_STUFFEDFOLDER, size_px) {
            return Some(bgra);
        }
    }
    let wide = to_wide_null("folder");
    let tier = icon_tier_for_size(size_px);
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_DIRECTORY,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        );
        let sys_idx = if res != 0 { sfi.iIcon } else { -1 };
        if tier >= 1 {
            if sys_idx >= 0 {
                if let Some(bgra) = extract_sys_image_list_bgra(sys_idx, size_px) {
                    return Some(bgra);
                }
            }
            let mut sii = SHSTOCKICONINFO {
                cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
                ..Default::default()
            };
            if SHGetStockIconInfo(SIID_FOLDER, SHGSI_SYSICONINDEX, &mut sii).is_ok() {
                if let Some(bgra) = extract_sys_image_list_bgra(sii.iSysImageIndex, size_px) {
                    return Some(bgra);
                }
            }
        }
        lookup_or_cache_iicon(sys_idx, 0, || {
            let mut sfi_icon = SHFILEINFOW::default();
            let icon_res = SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_DIRECTORY,
                Some(&mut sfi_icon),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            );
            if icon_res != 0 {
                decode_and_destroy_hicon(sfi_icon.hIcon)
            } else {
                None
            }
        })
    }
}

fn query_stock_bgra(siid: SHSTOCKICONID, size_px: i32) -> Option<CachedBgra> {
    let tier = icon_tier_for_size(size_px);
    unsafe {
        let mut sii = SHSTOCKICONINFO {
            cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        let sys_idx = if SHGetStockIconInfo(siid, SHGSI_SYSICONINDEX, &mut sii).is_ok() {
            sii.iSysImageIndex
        } else {
            -1
        };
        if tier >= 1 && sys_idx >= 0 {
            if let Some(bgra) = extract_sys_image_list_bgra(sys_idx, size_px) {
                return Some(bgra);
            }
        }
        lookup_or_cache_iicon(sys_idx, 0, || {
            let mut sii_icon = SHSTOCKICONINFO {
                cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
                ..Default::default()
            };
            if SHGetStockIconInfo(siid, SHGSI_ICON | SHGSI_LARGEICON, &mut sii_icon).is_ok() {
                decode_and_destroy_hicon(sii_icon.hIcon)
            } else {
                None
            }
        })
    }
}

pub fn extract_path_icon_payload(path: &Path, size_px: i32, is_dir: bool) -> Option<IconPayload> {
    let _com = init_sta();
    if is_dir && has_broken_desktop_ini_icon(path) {
        return query_folder_bgra(size_px, false).map(bgra_payload);
    }

    let wide = to_wide_null(&path.to_string_lossy());
    if is_dir && path.parent().is_none() {
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        if drive_type == 4 {
            return extract_stock_payload(StockKind::Drive);
        }
    }

    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    let online_only = attrs != INVALID_FILE_ATTRIBUTES
        && CloudSyncState::from_attrs(attrs) == CloudSyncState::OnlineOnly;
    let tier = icon_tier_for_size(size_px);

    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let (file_attrs, flags) = if online_only {
            (
                if is_dir {
                    FILE_ATTRIBUTE_DIRECTORY
                } else {
                    FILE_ATTRIBUTE_NORMAL
                },
                SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
            )
        } else {
            (
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
                SHGFI_SYSICONINDEX,
            )
        };
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            file_attrs,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res != 0 && sfi.iIcon >= 0 {
            if tier >= 1 {
                if let Some(bgra) = extract_sys_image_list_bgra(sfi.iIcon, size_px) {
                    return Some(bgra_payload(bgra));
                }
            }
            if let Some(bgra) = lookup_or_cache_iicon(sfi.iIcon, 0, || {
                let mut sfi_icon = SHFILEINFOW::default();
                let icon_flags = if online_only {
                    SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES
                } else {
                    SHGFI_ICON | SHGFI_LARGEICON
                };
                let icon_res = SHGetFileInfoW(
                    PCWSTR(wide.as_ptr()),
                    file_attrs,
                    Some(&mut sfi_icon),
                    std::mem::size_of::<SHFILEINFOW>() as u32,
                    icon_flags,
                );
                if icon_res != 0 {
                    decode_and_destroy_hicon(sfi_icon.hIcon)
                } else {
                    None
                }
            }) {
                return Some(bgra_payload(bgra));
            }
        }
    }

    if online_only {
        if is_dir {
            return query_folder_bgra(size_px, false).map(bgra_payload);
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        return query_ext_bgra(&ext, size_px).map(bgra_payload);
    }

    extract_shell_thumbnail_opts(path, size_px, true)
        .and_then(decode_and_delete_hbitmap)
        .map(bgra_payload)
}

fn extract_shell_thumbnail_opts(path: &Path, size_px: i32, icon_only: bool) -> Option<HBITMAP> {
    let req = size_px.clamp(32, 256);
    unsafe {
        let wide = to_wide_null(&path.to_string_lossy());
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let factory: IShellItemImageFactory = windows::core::Interface::cast(&item).ok()?;
        let flags = if icon_only || (path.is_dir() && req <= 48) {
            SIIGBF_ICONONLY
        } else {
            SIIGBF_RESIZETOFIT
        };
        factory
            .GetImage(
                SIZE {
                    cx: req,
                    cy: req,
                },
                flags,
            )
            .ok()
    }
}

fn extract_recycle_bin_thumbnail(size_px: i32) -> Option<HBITMAP> {
    unsafe {
        let item: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).ok()?;
        let factory: IShellItemImageFactory = windows::core::Interface::cast(&item).ok()?;
        factory
            .GetImage(
                SIZE {
                    cx: size_px,
                    cy: size_px,
                },
                SIIGBF_RESIZETOFIT,
            )
            .ok()
    }
}

pub fn extract_ext_icon_payload(ext: &str, size_px: i32) -> Option<IconPayload> {
    let _com = init_sta();
    query_ext_bgra(ext, size_px).map(bgra_payload)
}

fn extract_stock_payload(kind: StockKind) -> Option<IconPayload> {
    match kind {
        StockKind::Network => {
            if let Some(bgra) = shell_verbs::extract_icon_spec_bgra(
                r"%SystemRoot%\System32\imageres.dll,-25",
                64,
            ) {
                Some(bgra_payload(bgra))
            } else if let Some(bgra) = extract_shell_uri_thumbnail(
                "shell:::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}",
                64,
            )
            .and_then(decode_and_delete_hbitmap)
            {
                Some(bgra_payload(bgra))
            } else {
                query_stock_bgra(SIID_WORLD, 64).map(bgra_payload)
            }
        }
        StockKind::OneDrive => {
            shell_verbs::extract_icon_spec_bgra(r"%SystemRoot%\System32\imageres.dll,-1043", 64)
                .or_else(|| {
                    shell_verbs::extract_icon_spec_bgra(r"%SystemRoot%\System32\OneDrive.ico", 64)
                })
                .or_else(|| {
                    shell_verbs::extract_icon_spec_bgra(
                        r"%SystemRoot%\System32\imageres.dll,-1040",
                        64,
                    )
                })
                .map(bgra_payload)
        }
        _ => {
            let siid = match kind {
                StockKind::Folder => SIID_FOLDER,
                StockKind::Drive => SIID_DRIVEFIXED,
                StockKind::Recycle => SIID_RECYCLER,
                StockKind::Network | StockKind::OneDrive => SIID_WORLD,
            };
            query_stock_bgra(siid, 64).map(bgra_payload)
        }
    }
}

fn process_icon_request(req: IconRequest, evt_tx: &Sender<FsEvent>) {
    match req {
        IconRequest::Path {
            key,
            path,
            size_px,
            is_dir,
        } => {
            let wide = to_wide_null(&path.to_string_lossy());
            let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
            if attrs != INVALID_FILE_ATTRIBUTES
                && CloudSyncState::from_attrs(attrs) == CloudSyncState::OnlineOnly
            {
                return;
            }
            if is_dir && path.parent().is_none() {
                let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
                let payload = if drive_type == 4 {
                    extract_stock_payload(StockKind::Drive)
                } else {
                    extract_path_icon_payload(&path, size_px, true)
                };
                if let Some(payload) = payload {
                    let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                    post_wake();
                }
                return;
            }
            if is_dir && has_broken_desktop_ini_icon(&path) {
                if let Some(bgra) = query_folder_bgra(size_px, false) {
                    let _ = evt_tx.send(FsEvent::IconReady {
                        key,
                        payload: bgra_payload(bgra),
                    });
                    post_wake();
                }
            } else if is_dir && size_px <= 48 {
                if let Some(payload) = extract_path_icon_payload(&path, size_px, true) {
                    let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                    post_wake();
                }
            } else if let Some(bgra) =
                extract_shell_thumbnail_opts(&path, size_px, false).and_then(decode_and_delete_hbitmap)
            {
                let _ = evt_tx.send(FsEvent::IconReady {
                    key,
                    payload: bgra_payload(bgra),
                });
                post_wake();
            }
        }
        IconRequest::PathIconOnly {
            key,
            path,
            size_px,
            is_dir,
        } => {
            if let Some(payload) = extract_path_icon_payload(&path, size_px, is_dir) {
                let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                post_wake();
            }
        }
        IconRequest::ShellUri { key, uri, size_px } => {
            if let Some(bgra) =
                extract_shell_uri_thumbnail(&uri, size_px).and_then(decode_and_delete_hbitmap)
            {
                let _ = evt_tx.send(FsEvent::IconReady {
                    key,
                    payload: bgra_payload(bgra),
                });
                post_wake();
            }
        }
        IconRequest::Ext { key, ext, size_px } => {
            if let Some(payload) = extract_ext_icon_payload(&ext, size_px) {
                let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                post_wake();
            }
        }
        IconRequest::Folder {
            key,
            size_px,
            stuffed,
        } => {
            if let Some(bgra) = query_folder_bgra(size_px, stuffed) {
                let _ = evt_tx.send(FsEvent::IconReady {
                    key,
                    payload: bgra_payload(bgra),
                });
                post_wake();
            }
        }
        IconRequest::DirProbeBatch { paths } => {
            let mut states = Vec::with_capacity(paths.len());
            for p in paths {
                let non_empty = dir_has_any_child_win32(&p);
                states.push((p, non_empty));
            }
            if !states.is_empty() {
                let _ = evt_tx.send(FsEvent::DirOccupancy { states });
                post_wake();
            }
        }
        IconRequest::RecycleBin { key } => {
            if let Some(bgra) = query_stock_bgra(SIID_RECYCLER, 48) {
                let _ = evt_tx.send(FsEvent::IconReady {
                    key: key.clone(),
                    payload: bgra_payload(bgra),
                });
                post_wake();
            }
            let mut info = SHQUERYRBINFO {
                cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
                ..Default::default()
            };
            let is_full =
                unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info).is_ok() } && info.i64NumItems > 0;
            if is_full {
                if let Some(bgra) = query_stock_bgra(SIID_RECYCLERFULL, 48)
                    .or_else(|| extract_recycle_bin_thumbnail(48).and_then(decode_and_delete_hbitmap))
                {
                    let _ = evt_tx.send(FsEvent::IconReady {
                        key,
                        payload: bgra_payload(bgra),
                    });
                    post_wake();
                }
            }
        }
        IconRequest::Stock { key, kind } => {
            if let Some(payload) = extract_stock_payload(kind) {
                let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                post_wake();
            }
        }
        IconRequest::IconResource { key, spec } => {
            let expanded = expand_env_vars(spec.trim().trim_matches('"')).replace('/', "\\");
            let p = PathBuf::from(&expanded);
            let is_raster = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp" | "bmp"
                    )
                })
                .unwrap_or(false);
            if is_raster && p.is_file() {
                if let Some((width, height, px)) = crate::gfx::decode_file_to_bgra(&p, 64) {
                    let _ = evt_tx.send(FsEvent::IconReady {
                        key,
                        payload: IconPayload::Bgra {
                            width,
                            height,
                            pixels: Arc::from(px),
                        },
                    });
                    post_wake();
                }
            } else if let Some(bgra) = shell_verbs::extract_icon_spec_bgra(&spec, 64) {
                let _ = evt_tx.send(FsEvent::IconReady {
                    key,
                    payload: bgra_payload(bgra),
                });
                post_wake();
            }
        }
        IconRequest::PreloadCore => {
            preload_core_icons_stream(|key, payload| {
                let _ = evt_tx.send(FsEvent::IconReady { key, payload });
                post_wake();
            });
        }
    }
}

pub fn preload_core_icons_stream(mut emit: impl FnMut(String, IconPayload)) {
    let _com = init_sta();
    for (key, stuffed) in [("__folder_sm__", false), ("__folder_full_sm__", true)] {
        if let Some(bgra) = query_folder_bgra(48, stuffed) {
            emit(key.to_string(), bgra_payload(bgra));
        }
    }
    if let Some(bgra) = query_stock_bgra(SIID_DRIVEFIXED, 48) {
        emit("stock:drive".to_string(), bgra_payload(bgra));
    }
    if let Some(bgra) = query_stock_bgra(SIID_RECYCLER, 48) {
        emit("stock:recycle".to_string(), bgra_payload(bgra));
    }
    for ext in [
        "", "txt", "md", "pdf", "png", "jpg", "jpeg", "webp", "svg", "gif", "mp4", "mov", "mkv",
        "mp3", "wav", "zip", "7z", "rar", "exe", "msi", "lnk", "ps1", "bat", "rs", "js", "ts",
        "json", "toml", "py", "html", "css", "docx", "xlsx", "ini", "log", "dll",
    ] {
        if let Some(bgra) = query_ext_bgra(ext, 48) {
            emit(format!("ext_sm:{ext}"), bgra_payload(bgra));
        }
    }
    for (key, stuffed) in [("__folder_jumbo__", false), ("__folder_full_jumbo__", true)] {
        if let Some(bgra) = query_folder_bgra(256, stuffed) {
            emit(key.to_string(), bgra_payload(bgra));
        }
    }
    if let Some(p) = extract_stock_payload(StockKind::Network) {
        emit("stock:network".to_string(), p);
    }
    if let Some(p) = extract_stock_payload(StockKind::OneDrive) {
        emit("stock:onedrive".to_string(), p);
    }
}

pub fn preload_core_icons_sync() -> Vec<(String, IconPayload)> {
    let mut out = Vec::with_capacity(48);
    preload_core_icons_stream(|k, p| out.push((k, p)));
    out
}

const ICON_CACHE_MAGIC: &[u8; 8] = b"VLMCACH2";
const ICON_CACHE_VERSION: u32 = 2;
const ICON_CACHE_MAX_ENTRIES: usize = 220;
const ICON_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;

fn disk_icon_cache_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Velum")
        .join("icon_cache_v2.bin")
}

pub(crate) fn load_disk_icon_cache_from(path: &Path) -> Vec<(String, u32, u32, Arc<[u8]>)> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() < 16 || meta.len() > 16 * 1024 * 1024 {
        return Vec::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    if bytes.len() < 16 || &bytes[0..8] != ICON_CACHE_MAGIC {
        return Vec::new();
    }
    let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if version != ICON_CACHE_VERSION {
        return Vec::new();
    }
    let count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    if count > ICON_CACHE_MAX_ENTRIES {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    let mut pos = 16usize;
    for _ in 0..count {
        let Some(klen_bytes) = bytes.get(pos..pos + 2) else {
            return Vec::new();
        };
        let klen = u16::from_le_bytes([klen_bytes[0], klen_bytes[1]]) as usize;
        pos += 2;
        if klen == 0 || klen > 4096 {
            return Vec::new();
        }
        let Some(k_slice) = bytes.get(pos..pos + klen) else {
            return Vec::new();
        };
        let Ok(key) = std::str::from_utf8(k_slice) else {
            return Vec::new();
        };
        pos += klen;

        let Some(hdr) = bytes.get(pos..pos + 12) else {
            return Vec::new();
        };
        let width = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let height = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        let pix_len = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        pos += 12;

        if width == 0 || height == 0 || width > 1024 || height > 1024 {
            return Vec::new();
        }
        let expected_len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if pix_len != expected_len {
            return Vec::new();
        }
        let Some(pix_slice) = bytes.get(pos..pos + pix_len) else {
            return Vec::new();
        };
        pos += pix_len;

        out.push((key.to_string(), width, height, Arc::from(pix_slice)));
    }
    out
}

pub(crate) fn save_disk_icon_cache_to(path: &Path, entries: Vec<(String, u32, u32, Arc<[u8]>)>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut valid_entries: Vec<(String, u32, u32, Arc<[u8]>)> = Vec::new();
    let mut seen = HashSet::new();
    let mut total_bytes = 16usize;

    for (key, width, height, pixels) in entries {
        if valid_entries.len() >= ICON_CACHE_MAX_ENTRIES {
            break;
        }
        if key.is_empty() || key.len() > 4096 || width == 0 || height == 0 || width > 1024 || height > 1024 {
            continue;
        }
        let expected = (width as usize).saturating_mul(height as usize).saturating_mul(4);
        if pixels.len() != expected {
            continue;
        }
        let entry_bytes = 2 + key.len() + 12 + pixels.len();
        if total_bytes.saturating_add(entry_bytes) > ICON_CACHE_MAX_BYTES {
            continue;
        }
        if !seen.insert(key.clone()) {
            continue;
        }
        total_bytes += entry_bytes;
        valid_entries.push((key, width, height, pixels));
    }

    let mut buf = Vec::with_capacity(total_bytes);
    buf.extend_from_slice(ICON_CACHE_MAGIC);
    buf.extend_from_slice(&ICON_CACHE_VERSION.to_le_bytes());
    buf.extend_from_slice(&(valid_entries.len() as u32).to_le_bytes());
    for (key, width, height, pixels) in &valid_entries {
        buf.extend_from_slice(&(key.len() as u16).to_le_bytes());
        buf.extend_from_slice(key.as_bytes());
        buf.extend_from_slice(&width.to_le_bytes());
        buf.extend_from_slice(&height.to_le_bytes());
        buf.extend_from_slice(&(pixels.len() as u32).to_le_bytes());
        buf.extend_from_slice(pixels);
    }

    let tmp = path.with_extension("bin.tmp");
    if std::fs::write(&tmp, &buf).is_ok() {
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

pub fn load_disk_icon_cache() -> Vec<(String, u32, u32, Arc<[u8]>)> {
    load_disk_icon_cache_from(&disk_icon_cache_path())
}

pub fn save_disk_icon_cache(entries: Vec<(String, u32, u32, Arc<[u8]>)>) {
    save_disk_icon_cache_to(&disk_icon_cache_path(), entries);
}

fn run_watcher_loop(
    watch_rx: Receiver<PathBuf>,
    wake_raw: isize,
    evt_tx: Sender<FsEvent>,
    index_deltas: Arc<Mutex<PendingIndexDeltas>>,
    index_enabled: Arc<AtomicBool>,
    index_wake_tx: Sender<()>,
) {
    let mut current_dir: Option<PathBuf> = None;
    let wake_handle = if wake_raw != 0 {
        Some(windows::Win32::Foundation::HANDLE(wake_raw as *mut _))
    } else {
        None
    };
    let mut last_notify: Option<(PathBuf, std::time::Instant)> = None;
    let mut last_sub_notify: Option<(PathBuf, std::time::Instant)> = None;
    let close_wake = |wh: Option<windows::Win32::Foundation::HANDLE>| {
        if let Some(h) = wh {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    };
    loop {
        let dir = match current_dir.take() {
            Some(d) => d,
            None => match watch_rx.recv() {
                Ok(d) => d,
                Err(_) => {
                    close_wake(wake_handle);
                    return;
                }
            },
        };
        let mut latest = dir;
        while let Ok(newer) = watch_rx.try_recv() {
            latest = newer;
        }
        if let Some(wh) = wake_handle {
            unsafe {
                let _ = ResetEvent(wh);
            }
        }

        let wide = to_wide_null(&latest.to_string_lossy());
        unsafe {
            let Ok(dir_handle) = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            ) else {
                continue;
            };
            if dir_handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let Ok(io_event) = CreateEventW(None, true, false, None) else {
                let _ = CloseHandle(dir_handle);
                continue;
            };

            let mut buf = vec![0u8; 64 * 1024];
            let mut overlapped = windows::Win32::System::IO::OVERLAPPED {
                hEvent: io_event,
                ..Default::default()
            };

            let mut disconnected = false;
            'watch: loop {
                match watch_rx.try_recv() {
                    Ok(newer) => {
                        current_dir = Some(newer);
                        break 'watch;
                    }
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break 'watch;
                    }
                    Err(crossbeam_channel::TryRecvError::Empty) => {}
                }
                if let Some(wh) = wake_handle {
                    let _ = ResetEvent(wh);
                }
                match watch_rx.try_recv() {
                    Ok(newer) => {
                        current_dir = Some(newer);
                        break 'watch;
                    }
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break 'watch;
                    }
                    Err(crossbeam_channel::TryRecvError::Empty) => {}
                }
                let _ = ResetEvent(io_event);
                let watch_subtree = latest.parent().is_some();
                let ok = ReadDirectoryChangesW(
                    dir_handle,
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    watch_subtree,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_DIR_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE,
                    None,
                    Some(&mut overlapped),
                    None,
                );
                if ok.is_err() {
                    break 'watch;
                }

                loop {
                    match watch_rx.try_recv() {
                        Ok(newer) => {
                            current_dir = Some(newer);
                            break 'watch;
                        }
                        Err(crossbeam_channel::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break 'watch;
                        }
                        Err(crossbeam_channel::TryRecvError::Empty) => {}
                    }
                    let wait = if let Some(wh) = wake_handle {
                        let handles = [io_event, wh];
                        WaitForMultipleObjects(&handles, false, windows::Win32::System::Threading::INFINITE)
                    } else {
                        let handles = [io_event];
                        WaitForMultipleObjects(&handles, false, 180)
                    };
                    if wait.0 == WAIT_OBJECT_0.0 + 1 {
                        if let Some(wh) = wake_handle {
                            let _ = ResetEvent(wh);
                        }
                        continue;
                    }
                    if wait == WAIT_OBJECT_0 {
                        let mut bytes = 0u32;
                        if GetOverlappedResult(dir_handle, &overlapped, &mut bytes, false).is_ok() {
                            let mut direct_relevant = bytes == 0;
                            let mut dirty_children: Vec<PathBuf> = Vec::new();
                            let track_index = index_enabled.load(Ordering::Relaxed);
                            let mut idx_upserts: Vec<PathBuf> = Vec::new();
                            let mut idx_removals: Vec<PathBuf> = Vec::new();
                            if bytes > 0 {
                                let buf_len = (bytes as usize).min(buf.len());
                                let mut off = 0usize;
                                let header_size = std::mem::size_of::<FILE_NOTIFY_INFORMATION>();
                                while off + header_size <= buf_len {
                                    let info = &*(buf.as_ptr().add(off) as *const FILE_NOTIFY_INFORMATION);
                                    let name_bytes = info.FileNameLength as usize;
                                    let name_off = off + std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
                                    if name_off + name_bytes <= buf_len {
                                        let name_len = name_bytes / 2;
                                        let name_slice = std::slice::from_raw_parts(info.FileName.as_ptr(), name_len);
                                        let fname = String::from_utf16_lossy(name_slice);
                                        let top_part = fname.split(['\\', '/']).next().unwrap_or("");
                                        let is_noisy = top_part.is_empty()
                                            || top_part.eq_ignore_ascii_case(".git")
                                            || top_part.eq_ignore_ascii_case("AppData")
                                            || top_part.eq_ignore_ascii_case("$Recycle.Bin");
                                        let is_dir_action = matches!(
                                            info.Action,
                                            FILE_ACTION_ADDED
                                                | FILE_ACTION_REMOVED
                                                | FILE_ACTION_MODIFIED
                                                | FILE_ACTION_RENAMED_OLD_NAME
                                                | FILE_ACTION_RENAMED_NEW_NAME
                                        );
                                        if is_dir_action && !is_noisy {
                                            if track_index {
                                                let full_changed = latest.join(&fname);
                                                match info.Action {
                                                    FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => {
                                                        if idx_removals.len() < 256 {
                                                            idx_removals.push(full_changed);
                                                        }
                                                    }
                                                    _ => {
                                                        if idx_upserts.len() < 256 {
                                                            idx_upserts.push(full_changed);
                                                        }
                                                    }
                                                }
                                            }
                                            if fname.contains('\\') || fname.contains('/') {
                                                if dirty_children.len() < 16 {
                                                    let child = latest.join(top_part);
                                                    if !dirty_children.contains(&child) {
                                                        dirty_children.push(child);
                                                    }
                                                }
                                            } else {
                                                direct_relevant = true;
                                            }
                                        }
                                    }
                                    if info.NextEntryOffset == 0 {
                                        break;
                                    }
                                    let next = off.saturating_add(info.NextEntryOffset as usize);
                                    if next <= off || next >= buf_len {
                                        break;
                                    }
                                    off = next;
                                }
                            }
                            if !idx_upserts.is_empty() || !idx_removals.is_empty() {
                                let mut g = index_deltas.lock();
                                if g.upserts.len() + idx_upserts.len() <= 8192 {
                                    g.upserts.extend(idx_upserts);
                                }
                                if g.removals.len() + idx_removals.len() <= 8192 {
                                    g.removals.extend(idx_removals);
                                }
                                drop(g);
                                let _ = index_wake_tx.try_send(());
                            }
                            let now = std::time::Instant::now();
                            let mut woke = false;
                            if direct_relevant {
                                let throttled = last_notify.as_ref().is_some_and(|(prev_d, ts)| {
                                    *prev_d == latest && now.duration_since(*ts) < std::time::Duration::from_millis(220)
                                });
                                if !throttled {
                                    last_notify = Some((latest.clone(), now));
                                    let _ = evt_tx.send(FsEvent::DirChanged {
                                        dir: latest.clone(),
                                    });
                                    woke = true;
                                }
                            }
                            if !dirty_children.is_empty() {
                                let sub_throttled = last_sub_notify.as_ref().is_some_and(|(prev_d, ts)| {
                                    *prev_d == latest && now.duration_since(*ts) < std::time::Duration::from_millis(1500)
                                });
                                if !sub_throttled {
                                    last_sub_notify = Some((latest.clone(), now));
                                    let _ = evt_tx.send(FsEvent::FolderDirtyHint {
                                        children: dirty_children,
                                    });
                                    woke = true;
                                }
                            }
                            if woke {
                                post_wake();
                            }
                        }
                        break;
                    }
                }
            }

            let _ = windows::Win32::System::IO::CancelIo(dir_handle);
            let mut cancel_bytes = 0u32;
            let _ = GetOverlappedResult(dir_handle, &overlapped, &mut cancel_bytes, true);
            let _ = SetEvent(io_event);
            let _ = CloseHandle(io_event);
            let _ = CloseHandle(dir_handle);
            if disconnected {
                close_wake(wake_handle);
                return;
            }
        }
    }
}

fn extract_shell_uri_thumbnail(uri: &str, size_px: i32) -> Option<HBITMAP> {
    unsafe {
        let wide = to_wide_null(uri);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let factory: IShellItemImageFactory = windows::core::Interface::cast(&item).ok()?;
        factory
            .GetImage(
                SIZE {
                    cx: size_px,
                    cy: size_px,
                },
                SIIGBF_ICONONLY,
            )
            .ok()
    }
}

fn reg_read_dword(root: HKEY, subkey: &str, value_name: PCWSTR) -> Option<u32> {
    let sub_w = to_wide_null(subkey);
    let mut val = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    unsafe {
        if RegGetValueW(
            root,
            PCWSTR(sub_w.as_ptr()),
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut bytes),
        )
        .is_ok()
        {
            Some(val)
        } else {
            None
        }
    }
}

pub fn discover_wsl_distros() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let base_key = "Software\\Microsoft\\Windows\\CurrentVersion\\Lxss";
    let base_w = to_wide_null(base_key);
    unsafe {
        let mut h_lxss = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(base_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut h_lxss,
        )
        .is_err()
        {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut sub_buf = [0u16; 256];
            let mut sub_len = sub_buf.len() as u32;
            if RegEnumKeyExW(
                h_lxss,
                idx,
                Some(PWSTR(sub_buf.as_mut_ptr())),
                &mut sub_len,
                None,
                None,
                None,
                None,
            )
            .is_err()
            {
                break;
            }
            idx += 1;
            let sub_name = String::from_utf16_lossy(&sub_buf[..sub_len as usize]);
            let sub_path = format!("{base_key}\\{sub_name}");
            let state = reg_read_dword(HKEY_CURRENT_USER, &sub_path, w!("State"));
            if state == Some(0) {
                continue;
            }
            if let Some(name) = reg_read_sz(HKEY_CURRENT_USER, &sub_path, w!("DistributionName")) {
                if !name.is_empty() {
                    out.push((
                        format!("WSL: {name}"),
                        PathBuf::from(format!("\\\\wsl.localhost\\{name}")),
                    ));
                }
            }
        }
        let _ = RegCloseKey(h_lxss);
    }
    out.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    out
}

pub fn enumerate_mtp_devices() -> Vec<(String, String)> {
    let _com = init_sta();
    let mut out = Vec::new();
    unsafe {
        let Ok(pc_item): Result<IShellItem, _> =
            SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None)
        else {
            return out;
        };
        let Ok(enum_items): Result<IEnumShellItems, _> = pc_item.BindToHandler(None, &BHID_EnumItems)
        else {
            return out;
        };
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            let Some(item) = batch[0].take() else {
                continue;
            };
            let is_fs = item
                .GetAttributes(SFGAO_FILESYSTEM)
                .map(|a| (a.0 & SFGAO_FILESYSTEM.0) != 0)
                .unwrap_or(true);
            if is_fs {
                continue;
            }
            let parsing_path = item
                .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                .ok()
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
                .unwrap_or_default();
            if !parsing_path.starts_with("::") {
                continue;
            }
            let name = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .ok()
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| parsing_path.clone());
            out.push((name, parsing_path));
        }
    }
    out
}

pub fn scan_mtp_dir(parsing_path: &Path) -> Result<Vec<FileEntry>, String> {
    let _com = init_sta();
    let wide = to_wide_null(&parsing_path.to_string_lossy());
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
            .map_err(|e| e.message())?;
        let enum_items: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| e.message())?;
        let now = now_unix_secs();
        let (ny, nm, nd, _, _, _) = format_local_date_parts(now);
        let now_day = civil_days(ny as i32, nm as u32, nd as u32);
        let mut entries = Vec::new();
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            let Some(item) = batch[0].take() else {
                continue;
            };
            let item_parsing = item
                .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                .ok()
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
                .unwrap_or_default();
            let name = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .ok()
                .map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as *const _));
                    s
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| item_parsing.clone());
            if item_parsing.is_empty() && name.is_empty() {
                continue;
            }
            let attrs = item
                .GetAttributes(SFGAO_FOLDER | SFGAO_STREAM)
                .map(|a| a.0)
                .unwrap_or(0);
            let is_dir = (attrs & SFGAO_FOLDER.0) != 0 && (attrs & SFGAO_STREAM.0) == 0;
            let mut size = 0u64;
            let mut modified_unix = 0u64;
            if let Ok(item2) = item.cast::<IShellItem2>() {
                if !is_dir {
                    if let Ok(sz) = item2.GetUInt64(&PKEY_Size) {
                        size = sz;
                    }
                }
                if let Ok(ft) = item2.GetFileTime(&PKEY_DateModified) {
                    modified_unix = filetime_to_unix(ft);
                }
            }
            let ext = if is_dir {
                String::new()
            } else {
                Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            let kind = if is_dir {
                FileKind::Folder
            } else {
                classify_ext_lower(&ext)
            };
            let entry_path = if item_parsing.is_empty() {
                parsing_path.join(&name)
            } else {
                PathBuf::from(&item_parsing)
            };
            entries.push(FileEntry {
                display_rel: name.clone(),
                name,
                path: entry_path,
                is_dir,
                is_hidden: false,
                is_reparse: false,
                size: if is_dir { 0 } else { size },
                modified_unix,
                modified_label: format_relative_time_with_day(modified_unix, now, now_day),
                size_label: if is_dir { String::new() } else { format_size(size) },
                kind,
                ext,
                tag: None,
                cloud_state: CloudSyncState::None,
            });
        }
        Ok(entries)
    }
}

pub fn copy_mtp_item_to_path(
    parsing_path: &Path,
    dest_file: &Path,
    cancel: &AtomicBool,
) -> Result<u64, String> {
    use std::io::Write;
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }
    let _com = init_sta();
    let wide = to_wide_null(&parsing_path.to_string_lossy());
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
            .map_err(|e| e.message())?;
        let stream: IStream = item
            .BindToHandler(None, &BHID_Stream)
            .map_err(|e| e.message())?;
        if let Some(parent) = dest_file.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let mut file = std::fs::File::create(dest_file).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = std::fs::remove_file(dest_file);
                return Err("Cancelled".to_string());
            }
            let mut read_bytes = 0u32;
            let hr = stream.Read(
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                Some(&mut read_bytes),
            );
            if hr.is_err() {
                drop(file);
                let _ = std::fs::remove_file(dest_file);
                return Err(format!("MTP stream read failed (0x{:08X})", hr.0 as u32));
            }
            if read_bytes == 0 {
                break;
            }
            if let Err(e) = file.write_all(&buf[..read_bytes as usize]) {
                drop(file);
                let _ = std::fs::remove_file(dest_file);
                return Err(e.to_string());
            }
            total = total.saturating_add(read_bytes as u64);
        }
        Ok(total)
    }
}

pub fn enumerate_network_resources(container_unc: Option<&str>) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Some(unc) = container_unc {
        let remote_w = to_wide_null(unc);
        let mut nr = NETRESOURCEW {
            dwScope: RESOURCE_GLOBALNET,
            dwType: RESOURCETYPE_DISK,
            dwUsage: RESOURCEUSAGE_CONTAINER.0,
            lpRemoteName: windows::core::PWSTR(remote_w.as_ptr() as *mut _),
            ..Default::default()
        };
        collect_wnet(RESOURCE_GLOBALNET, Some(&mut nr), 1, &mut seen, &mut entries);
        return entries;
    }

    collect_wnet(RESOURCE_CONNECTED, None, 0, &mut seen, &mut entries);
    collect_wnet(RESOURCE_REMEMBERED, None, 0, &mut seen, &mut entries);

    for (label, wsl_path) in discover_wsl_distros() {
        let unc = wsl_path.to_string_lossy().to_string();
        if seen.insert(unc.to_ascii_lowercase()) {
            entries.push(FileEntry {
                display_rel: unc,
                name: label,
                path: wsl_path,
                is_dir: true,
                is_hidden: false,
                is_reparse: false,
                size: 0,
                modified_unix: 0,
                modified_label: "WSL Distro".into(),
                size_label: String::new(),
                kind: FileKind::Folder,
                ext: String::new(),
                tag: None,
                cloud_state: CloudSyncState::None,
            });
        }
    }

    for (name, parsing_path) in enumerate_mtp_devices() {
        if seen.insert(parsing_path.to_ascii_lowercase()) {
            entries.push(FileEntry {
                display_rel: parsing_path.clone(),
                name,
                path: PathBuf::from(&parsing_path),
                is_dir: true,
                is_hidden: false,
                is_reparse: false,
                size: 0,
                modified_unix: 0,
                modified_label: "Portable Device".into(),
                size_label: String::new(),
                kind: FileKind::Folder,
                ext: String::new(),
                tag: None,
                cloud_state: CloudSyncState::None,
            });
        }
    }

    collect_shell_network_devices(&mut seen, &mut entries);

    entries.sort_by(|a, b| {
        let rank = |m: &str| match m {
            "Mapped Drive" => 0,
            "Shared Folder" => 1,
            "WSL Distro" => 2,
            "Portable Device" => 3,
            "Network Computer" => 4,
            _ => 5,
        };
        rank(&a.modified_label)
            .cmp(&rank(&b.modified_label))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    entries
}

fn collect_shell_network_devices(seen: &mut HashSet<String>, out: &mut Vec<FileEntry>) {
    let _com = init_sta();
    unsafe {
        let Ok(net_item): Result<IShellItem, _> =
            SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)
        else {
            return;
        };
        let Ok(enum_items): Result<IEnumShellItems, _> = net_item.BindToHandler(None, &BHID_EnumItems) else {
            return;
        };
        let mut batch: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        while enum_items.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched == 1 {
            if let Some(item) = batch[0].take() {
                let display = item
                    .GetDisplayName(SIGDN_NORMALDISPLAY)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_default();
                let parsing = item
                    .GetDisplayName(SIGDN_PARENTRELATIVEFORADDRESSBAR)
                    .ok()
                    .map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                        s
                    })
                    .unwrap_or_else(|| format!("\\\\{display}"));
                let unc = if parsing.starts_with("\\\\") {
                    parsing
                } else if !display.is_empty() {
                    format!("\\\\{display}")
                } else {
                    continue;
                };
                if seen.insert(unc.to_ascii_lowercase()) {
                    let label = if display.is_empty() {
                        unc.trim_start_matches('\\').to_string()
                    } else {
                        display
                    };
                    out.push(FileEntry {
                        display_rel: unc.clone(),
                        name: label,
                        path: PathBuf::from(&unc),
                        is_dir: true,
                        is_hidden: false,
                        is_reparse: false,
                        size: 0,
                        modified_unix: 0,
                        modified_label: "Network Computer".into(),
                        size_label: String::new(),
                        kind: FileKind::Folder,
                        ext: String::new(),
                        tag: None,
                        cloud_state: CloudSyncState::None,
                    });
                }
            }
        }
    }
}

fn collect_wnet(
    scope: windows::Win32::NetworkManagement::WNet::NET_RESOURCE_SCOPE,
    root: Option<*const NETRESOURCEW>,
    max_depth: usize,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<FileEntry>,
) {
    unsafe {
        let mut henum = HANDLE::default();
        if WNetOpenEnumW(scope, RESOURCETYPE_DISK, RESOURCEUSAGE_NONE, root, &mut henum).0 != 0 {
            return;
        }
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let mut count = u32::MAX;
            let mut buf_size = buf.len() as u32;
            let err = WNetEnumResourceW(henum, &mut count, buf.as_mut_ptr() as *mut _, &mut buf_size);
            if err.0 == 234 {
                let new_len = (buf_size as usize).max(buf.len() * 2).min(4 * 1024 * 1024);
                if new_len <= buf.len() {
                    break;
                }
                buf.resize(new_len, 0);
                continue;
            }
            if err.0 != 0 || count == 0 {
                break;
            }
            let slice = std::slice::from_raw_parts(buf.as_ptr() as *const NETRESOURCEW, count as usize);
            for item in slice {
                let remote = pwstr_to_string(item.lpRemoteName);
                let local = pwstr_to_string(item.lpLocalName);
                let is_container = (item.dwUsage & RESOURCEUSAGE_CONTAINER.0) != 0;

                if !remote.is_empty() && remote.starts_with("\\\\") {
                    let key = remote.to_ascii_lowercase();
                    if seen.insert(key) {
                        let name = if !local.is_empty() {
                            format!("{local} ({remote})")
                        } else {
                            remote.trim_start_matches('\\').to_string()
                        };
                        let nav_path = if !local.is_empty() {
                            PathBuf::from(format!("{local}\\"))
                        } else {
                            PathBuf::from(&remote)
                        };
                        let modified_label = if !local.is_empty() {
                            "Mapped Drive".into()
                        } else if is_container {
                            "Network".into()
                        } else {
                            "Shared Folder".into()
                        };
                        out.push(FileEntry {
                            display_rel: remote.clone(),
                            name,
                            path: nav_path,
                            is_dir: true,
                            is_hidden: false,
                            is_reparse: false,
                            size: 0,
                            modified_unix: 0,
                            modified_label,
                            size_label: String::new(),
                            kind: FileKind::Folder,
                            ext: String::new(),
                            tag: None,
                            cloud_state: CloudSyncState::None,
                        });
                    }
                } else if is_container && max_depth > 0 {
                    collect_wnet(scope, Some(item as *const NETRESOURCEW), max_depth - 1, seen, out);
                }
            }
        }
        let _ = WNetCloseEnum(henum);
    }
}

pub fn available_drive_letters() -> Vec<String> {
    let mut out = vec!["None (UNC path only)".to_string()];
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    for idx in (3..26).rev() {
        if (mask & (1 << idx)) == 0 {
            let ch = (b'A' + idx as u8) as char;
            out.push(format!("{ch}:"));
        }
    }
    out
}

fn connect_network_share_impl(
    unc: &str,
    drive_letter: Option<&str>,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let trimmed_unc = unc.trim();
    let remote_w = to_wide_null(trimmed_unc);
    let local_str = drive_letter
        .map(|d| d.trim().trim_end_matches('\\').to_string())
        .filter(|d| d.len() == 2 && d.ends_with(':'));
    let local_w = local_str.as_ref().map(|d| to_wide_null(d));
    let user_w = username
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(to_wide_null);
    let pass_w = password.map(to_wide_null);
    let nr = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: local_w
            .as_ref()
            .map(|w| windows::core::PWSTR(w.as_ptr() as *mut _))
            .unwrap_or(windows::core::PWSTR::null()),
        lpRemoteName: windows::core::PWSTR(remote_w.as_ptr() as *mut _),
        ..Default::default()
    };
    let flags = if local_str.is_some() {
        windows::Win32::NetworkManagement::WNet::CONNECT_UPDATE_PROFILE
    } else {
        windows::Win32::NetworkManagement::WNet::NET_CONNECT_FLAGS(0)
    };
    unsafe {
        let err = WNetAddConnection2W(
            &nr,
            pass_w
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            user_w
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            flags,
        );
        if err.0 == 0 {
            Ok(local_str.map(|d| PathBuf::from(format!("{d}\\"))))
        } else if matches!(err.0, 5 | 86 | 1219 | 1312 | 1326) {
            Err(format!("SMB_AUTH_REQUIRED:{trimmed_unc}"))
        } else {
            Err(format!("Windows error {}", err.0))
        }
    }
}

pub fn connect_network_share(unc: &str, drive_letter: Option<&str>) -> Result<Option<PathBuf>, String> {
    connect_network_share_impl(unc, drive_letter, None, None)
}

pub fn connect_network_share_auth(
    unc: &str,
    drive_letter: Option<&str>,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<(), String> {
    connect_network_share_impl(unc, drive_letter, username, password).map(|_| ())
}

pub fn disconnect_network_drive(local_or_unc: &str) -> Result<(), String> {
    let target = local_or_unc.trim().trim_end_matches('\\');
    if target.is_empty() {
        return Err("Empty target".into());
    }
    let wide = to_wide_null(target);
    unsafe {
        let err = windows::Win32::NetworkManagement::WNet::WNetCancelConnection2W(
            PCWSTR(wide.as_ptr()),
            windows::Win32::NetworkManagement::WNet::CONNECT_UPDATE_PROFILE,
            true,
        );
        if err.0 == 0 {
            Ok(())
        } else {
            Err(format!("Windows error {}", err.0))
        }
    }
}

unsafe fn pwstr_to_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.0.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_and_ext_icons_load() {
        let _com = init_sta();
        let h48 = query_folder_bgra(48, false);
        let h256 = query_folder_bgra(256, false);
        let hf48 = query_folder_bgra(48, true);
        let hf256 = query_folder_bgra(256, true);
        let e48 = query_ext_bgra("txt", 48);
        let e256 = query_ext_bgra("zip", 256);
        let count_alpha = |(w, hp, px): CachedBgra| -> (u32, u32, usize) {
            let nz = px.chunks_exact(4).filter(|c| c[3] > 8).count();
            (w, hp, nz)
        };
        let s48 = h48.map(count_alpha);
        let s256 = h256.map(count_alpha);
        let sf48 = hf48.map(count_alpha);
        let sf256 = hf256.map(count_alpha);
        let se48 = e48.map(count_alpha);
        let se256 = e256.map(count_alpha);
        eprintln!("s48={s48:?} s256={s256:?} sf48={sf48:?} sf256={sf256:?} se48={se48:?} se256={se256:?}");
        assert!(s48.map(|(_, _, n)| n > 0).unwrap_or(false));
        assert!(s256.map(|(_, _, n)| n > 0).unwrap_or(false));
        assert!(sf48.map(|(_, _, n)| n > 0).unwrap_or(false));
        assert!(sf256.map(|(_, _, n)| n > 0).unwrap_or(false));
        assert!(se48.map(|(_, _, n)| n > 0).unwrap_or(false));
        assert!(se256.map(|(_, _, n)| n > 0).unwrap_or(false));
    }

    #[test]
    fn pdf_preview_renders_multipage_pdf() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let s1 = "BT /F1 18 Tf 24 190 Td (Velum PDF Page 1) Tj ET";
        let s2 = "BT /F1 18 Tf 24 190 Td (Velum PDF Page 2) Tj ET";
        let objs = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>\nendobj\n".to_string(),
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 320] /Contents 4 0 R /Resources << /Font << /F1 7 0 R >> >> >>\nendobj\n".to_string(),
            format!("4 0 obj\n<< /Length {} >>\nstream\n{s1}\nendstream\nendobj\n", s1.len()),
            "5 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 320] /Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >> >>\nendobj\n".to_string(),
            format!("6 0 obj\n<< /Length {} >>\nstream\n{s2}\nendstream\nendobj\n", s2.len()),
            "7 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        ];
        for o in &objs {
            offsets.push(pdf.len());
            pdf.extend_from_slice(o.as_bytes());
        }
        let xref_pos = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", objs.len() + 1).as_bytes());

        let path = std::env::temp_dir().join(format!("velum_pdf_test_{}.pdf", std::process::id()));
        std::fs::write(&path, &pdf).unwrap();

        let p0 = render_pdf_page(&path, 0).expect("page 0 rendered");
        assert_eq!(p0.0, 0);
        assert_eq!(p0.1, 2);
        assert!(p0.2.starts_with(b"\x89PNG"));

        let p1 = render_pdf_page(&path, 1).expect("page 1 rendered");
        assert_eq!(p1.0, 1);
        assert_eq!(p1.1, 2);
        assert!(p1.2.starts_with(b"\x89PNG"));
        assert_ne!(p0.2, p1.2);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cloud_sync_state_and_provider_helpers() {
        assert_eq!(CloudSyncState::from_attrs(0x0040_0000), CloudSyncState::OnlineOnly);
        assert_eq!(CloudSyncState::from_attrs(0x0004_0000), CloudSyncState::OnlineOnly);
        assert_eq!(CloudSyncState::from_attrs(0x0000_1000), CloudSyncState::OnlineOnly);
        assert_eq!(CloudSyncState::from_attrs(0x0008_0000), CloudSyncState::AlwaysLocal);
        assert_eq!(CloudSyncState::from_attrs(0x0010_0000), CloudSyncState::LocallyAvailable);
        assert_eq!(CloudSyncState::from_attrs(0x0000_0020), CloudSyncState::None);

        assert_eq!(CloudProvider::from_name("OneDrive - Contoso"), CloudProvider::OneDrive);
        assert_eq!(CloudProvider::from_name("Google Drive"), CloudProvider::GoogleDrive);
        assert_eq!(CloudProvider::from_name("iCloud Drive"), CloudProvider::ICloud);
        assert_eq!(CloudProvider::from_name("Dropbox"), CloudProvider::Dropbox);
        assert_eq!(CloudProvider::from_name("Proton Drive"), CloudProvider::ProtonDrive);
    }

    #[test]
    fn parse_driveway_account_pb_extracts_email_and_quota() {
        let enc_varint = |mut v: u64, out: &mut Vec<u8>| {
            loop {
                let mut b = (v & 0x7f) as u8;
                v >>= 7;
                if v != 0 {
                    b |= 0x80;
                }
                out.push(b);
                if v == 0 {
                    break;
                }
            }
        };
        let wrap_msg = |field: u64, body: &[u8], out: &mut Vec<u8>| {
            enc_varint((field << 3) | 2, out);
            enc_varint(body.len() as u64, out);
            out.extend_from_slice(body);
        };
        let mut user = Vec::new();
        wrap_msg(8, b"test@gmail.com", &mut user);
        let mut qinner = Vec::new();
        enc_varint((1 << 3) | 0, &mut qinner);
        enc_varint(5_497_558_138_880, &mut qinner);
        enc_varint((3 << 3) | 0, &mut qinner);
        enc_varint(29_345_875_854, &mut qinner);
        let mut qouter = Vec::new();
        wrap_msg(1, &qinner, &mut qouter);
        let mut f2 = Vec::new();
        wrap_msg(1, &user, &mut f2);
        wrap_msg(3, &qouter, &mut f2);
        let mut root = Vec::new();
        wrap_msg(2, &f2, &mut root);

        let (email, used, total) = parse_driveway_account_pb(&root);
        assert_eq!(email.as_deref(), Some("test@gmail.com"));
        assert_eq!(used, Some(29_345_875_854));
        assert_eq!(total, Some(5_497_558_138_880));
    }

    #[test]
    fn cloud_config_parsers_and_edge_cases() {
        let dropbox_json = r#"{"personal":{"path":"C:\\Users\\Alice\\Dropbox"},"business":{"path":"D:/Work\u0020Box/Dropbox"}}"#;
        let entries = parse_dropbox_info_entries(dropbox_json);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], (PathBuf::from(r"C:\Users\Alice\Dropbox"), Some("personal".to_string())));
        assert_eq!(entries[1], (PathBuf::from(r"D:\Work Box\Dropbox"), Some("business".to_string())));

        let nc_cfg = "[Accounts]\n0\\Folders\\1\\localPath=C:/Users/Alice/Nextcloud/\nlocalPath=\"D:\\ownCloud\"\n";
        let nc = parse_sync_cfg_local_paths(nc_cfg);
        assert_eq!(nc, vec![PathBuf::from(r"C:\Users\Alice\Nextcloud\"), PathBuf::from(r"D:\ownCloud")]);

        assert_eq!(friendly_sync_provider("Box!S-1-5-21"), "Box");
        assert_eq!(friendly_sync_provider("XboxGames"), "XboxGames");
        assert_eq!(friendly_sync_provider("Sandbox!1"), "Sandbox");
        assert_eq!(friendly_sync_provider("ProtonDrive!S-1-5-21"), "Proton Drive");
        assert_eq!(friendly_sync_provider("iCloudDrive!S-1-5-21"), "iCloud");

        assert!(parse_ver_key("135.0.1.0") > parse_ver_key("99.0.0.0"));
        assert_eq!(
            norm_cloud_path(Path::new("C:/Users/Alice/OneDrive/")),
            norm_cloud_path(Path::new(r"C:\Users\Alice\OneDrive"))
        );
        assert_eq!(
            encode_sqlite_uri_path(Path::new(r"C:\Users\John Doe\a#b%c.db")),
            "file:///C:/Users/John%20Doe/a%23b%25c.db?mode=ro&immutable=1"
        );
    }

    #[test]
    fn drive_kind_ejectable_and_enumeration() {
        assert!(DriveKind::Removable.is_ejectable());
        assert!(DriveKind::ExternalUsb.is_ejectable());
        assert!(DriveKind::Optical.is_ejectable());
        assert!(!DriveKind::Fixed.is_ejectable());
        assert!(!DriveKind::Network.is_ejectable());
        assert!(!DriveKind::RamDisk.is_ejectable());

        let drives = enumerate_drives();
        assert!(!drives.is_empty());
        assert!(drives.iter().any(|d| d.path.to_string_lossy().starts_with("C:\\") || d.path.to_string_lossy().starts_with("c:\\")));
        assert!(drives.iter().all(|d| !ops::is_system_drive(&d.path) || !d.is_ejectable));
    }

    #[test]
    fn fast_local_date_and_parallel_folder_size_match_reference() {
        use windows::Win32::Foundation::SYSTEMTIME;
        let samples = [1_700_000_000u64, 1_719_800_000, 1_735_689_600, 1_798_700_000, 1_798_700_555];
        for ts in samples {
            let fast = format_local_date_parts(ts);
            let fast2 = format_local_date_parts(ts + 42);
            let ref_parts = |u: u64| unsafe {
                let ticks = u.saturating_add(11_644_473_600).saturating_mul(10_000_000);
                let ft = FILETIME {
                    dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
                    dwHighDateTime: (ticks >> 32) as u32,
                };
                let mut utc = SYSTEMTIME::default();
                let mut loc = SYSTEMTIME::default();
                FileTimeToSystemTime(&ft, &mut utc).unwrap();
                SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).unwrap();
                (loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute, loc.wSecond)
            };
            assert_eq!(fast, ref_parts(ts));
            assert_eq!(fast2, ref_parts(ts + 42));
        }

        let base = std::env::temp_dir().join(format!("velum_fsize_par_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub_a/nested")).unwrap();
        std::fs::create_dir_all(base.join("sub_b")).unwrap();
        std::fs::create_dir_all(base.join("sub_c")).unwrap();
        std::fs::write(base.join("root.bin"), vec![1u8; 1000]).unwrap();
        std::fs::write(base.join("sub_a/a.bin"), vec![2u8; 2500]).unwrap();
        std::fs::write(base.join("sub_a/nested/n.bin"), vec![3u8; 500]).unwrap();
        std::fs::write(base.join("sub_b/b.bin"), vec![4u8; 4000]).unwrap();

        let (tx, _rx) = unbounded::<FsEvent>();
        let gen_atom = AtomicU64::new(1);
        let updates = Mutex::new(Vec::new());
        let last_flush = Mutex::new(std::time::Instant::now());
        let (tot, approx) =
            compute_folder_size_smart(&base, 1, &gen_atom, 4, &updates, &last_flush, &tx).unwrap();
        assert_eq!(tot, 8000);
        assert!(!approx);

        let all_updates = updates.into_inner();
        assert!(all_updates.iter().any(|(p, b, _, done)| p == &base.join("sub_a") && *b == 3000 && *done));
        assert!(all_updates.iter().any(|(p, b, _, done)| p == &base.join("sub_b") && *b == 4000 && *done));
        assert!(all_updates.iter().any(|(p, b, _, done)| p == &base.join("sub_c") && *b == 0 && *done));
        assert!(all_updates.iter().any(|(p, b, _, done)| p == &base && *b == 8000 && *done));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wave1_wsl_and_mtp_discovery_smoke_no_panic() {
        let wsl = discover_wsl_distros();
        for (label, path) in &wsl {
            assert!(label.starts_with("WSL: "));
            assert!(path.to_string_lossy().starts_with("\\\\wsl.localhost\\"));
        }
        let mtp = enumerate_mtp_devices();
        for (name, parsing) in &mtp {
            assert!(!name.is_empty());
            assert!(parsing.starts_with("::"));
        }
    }

    #[test]
    fn wave1_transfer_kind_compress_extract_labels() {
        assert_eq!(transfer::TransferKind::Compress.verb_ing(), "Compressing");
        assert_eq!(transfer::TransferKind::Extract.verb_ing(), "Extracting");
        assert_eq!(transfer::TransferKind::Compress.label(), "Compress");
        assert_eq!(transfer::TransferKind::Extract.label(), "Extract");
    }

    #[test]
    fn wave1_quick_preview_docx_xlsx_svg_ttf_and_hex() {
        fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
            let mut out = Vec::new();
            let mut cd = Vec::new();
            for (name, payload) in entries {
                let local_off = out.len() as u32;
                let nb = name.as_bytes();
                let len = payload.len() as u32;
                out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(nb);
                out.extend_from_slice(payload);

                cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&20u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&len.to_le_bytes());
                cd.extend_from_slice(&len.to_le_bytes());
                cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u16.to_le_bytes());
                cd.extend_from_slice(&0u32.to_le_bytes());
                cd.extend_from_slice(&local_off.to_le_bytes());
                cd.extend_from_slice(nb);
            }
            let cd_off = out.len() as u32;
            let cd_len = cd.len() as u32;
            out.extend_from_slice(&cd);
            out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&cd_len.to_le_bytes());
            out.extend_from_slice(&cd_off.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let dir = std::env::temp_dir().join(format!("velum_wave1_prev_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let docx_p = dir.join("note.docx");
        let docx_xml = br#"<?xml version="1.0"?><w:document><w:body><w:p><w:r><w:t>Hello Docx</w:t></w:r></w:p></w:body></w:document>"#;
        std::fs::write(&docx_p, build_stored_zip(&[("word/document.xml", docx_xml)])).unwrap();
        match build_preview(&docx_p, false, FileKind::Document) {
            QuickPreviewData::Text { lines, .. } => assert_eq!(lines, vec!["Hello Docx".to_string()]),
            other => panic!("expected Text for docx, got {:?}", other),
        }

        let xlsx_p = dir.join("sheet.xlsx");
        let sst = br#"<sst><si><t>Item</t></si></sst>"#;
        let sheet = br#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><v>42</v></c></row></sheetData></worksheet>"#;
        std::fs::write(
            &xlsx_p,
            build_stored_zip(&[
                ("xl/sharedStrings.xml", sst),
                ("xl/worksheets/sheet1.xml", sheet),
            ]),
        )
        .unwrap();
        match build_preview(&xlsx_p, false, FileKind::Sheet) {
            QuickPreviewData::Text { lines, .. } => assert_eq!(lines, vec!["Item\t42".to_string()]),
            other => panic!("expected Text for xlsx, got {:?}", other),
        }

        let svg_p = dir.join("icon.svg");
        let svg_raw = b"<svg viewBox=\"0 0 16 16\"><rect width=\"16\" height=\"16\"/></svg>";
        std::fs::write(&svg_p, svg_raw).unwrap();
        match build_preview(&svg_p, false, FileKind::Image) {
            QuickPreviewData::Svg { svg_bytes, size_bytes, .. } => {
                assert_eq!(svg_bytes, svg_raw);
                assert_eq!(size_bytes, svg_raw.len() as u64);
            }
            other => panic!("expected Svg, got {:?}", other),
        }

        let font_name_utf16be: Vec<u8> = "Velum Sans"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let mut name_tbl = Vec::new();
        name_tbl.extend_from_slice(&0u16.to_be_bytes());
        name_tbl.extend_from_slice(&1u16.to_be_bytes());
        name_tbl.extend_from_slice(&18u16.to_be_bytes());
        name_tbl.extend_from_slice(&3u16.to_be_bytes());
        name_tbl.extend_from_slice(&1u16.to_be_bytes());
        name_tbl.extend_from_slice(&0x0409u16.to_be_bytes());
        name_tbl.extend_from_slice(&4u16.to_be_bytes());
        name_tbl.extend_from_slice(&(font_name_utf16be.len() as u16).to_be_bytes());
        name_tbl.extend_from_slice(&0u16.to_be_bytes());
        name_tbl.extend_from_slice(&font_name_utf16be);

        let mut ttf = Vec::new();
        ttf.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        ttf.extend_from_slice(&1u16.to_be_bytes());
        ttf.extend_from_slice(&16u16.to_be_bytes());
        ttf.extend_from_slice(&0u16.to_be_bytes());
        ttf.extend_from_slice(&0u16.to_be_bytes());
        ttf.extend_from_slice(b"name");
        ttf.extend_from_slice(&0u32.to_be_bytes());
        ttf.extend_from_slice(&28u32.to_be_bytes());
        ttf.extend_from_slice(&(name_tbl.len() as u32).to_be_bytes());
        ttf.extend_from_slice(&name_tbl);

        let ttf_p = dir.join("velum.ttf");
        std::fs::write(&ttf_p, &ttf).unwrap();
        match build_preview(&ttf_p, false, FileKind::File) {
            QuickPreviewData::Font { font_bytes, font_label, .. } => {
                assert_eq!(font_bytes, ttf);
                assert_eq!(font_label, "Velum Sans");
            }
            other => panic!("expected Font, got {:?}", other),
        }

        let bin_p = dir.join("payload.bin");
        let payload: Vec<u8> = (0..10_000usize).map(|i| (i & 0xFF) as u8).collect();
        std::fs::write(&bin_p, &payload).unwrap();
        match read_hex_preview(&bin_p, 8192) {
            QuickPreviewData::Hex { bytes, size_bytes, .. } => {
                assert_eq!(size_bytes, 10_000);
                assert_eq!(bytes.len(), 8192);
                assert_eq!(&bytes[..], &payload[..8192]);
            }
            other => panic!("expected Hex, got {:?}", other),
        }

        let engine = FsEngine::start();
        let _ = engine.tx.send(FsCommand::ReadHexPreview {
            gen_id: 77,
            path: bin_p.clone(),
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut got_hex = false;
        while std::time::Instant::now() < deadline {
            if let Ok(evt) = engine.rx.recv_timeout(std::time::Duration::from_millis(100)) {
                if let FsEvent::PreviewLoaded {
                    gen_id: 77,
                    data: QuickPreviewData::Hex { bytes, size_bytes, .. },
                } = evt
                {
                    assert_eq!(size_bytes, 10_000);
                    assert_eq!(bytes.len(), 8192);
                    got_hex = true;
                    break;
                }
            }
        }
        assert!(got_hex);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_icon_cache_roundtrip_and_corruption() {
        let dir = std::env::temp_dir().join(format!("velum_icon_cache_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache_file = dir.join("icon_cache_v2.bin");

        assert!(load_disk_icon_cache_from(&cache_file).is_empty());

        let px1: Arc<[u8]> = Arc::from(vec![0xAAu8; 4 * 4 * 4]);
        let px2: Arc<[u8]> = Arc::from(vec![0x55u8; 2 * 2 * 4]);
        let bad_px: Arc<[u8]> = Arc::from(vec![0x11u8; 10]);

        save_disk_icon_cache_to(
            &cache_file,
            vec![
                ("ext_sm:txt".to_string(), 4, 4, Arc::clone(&px1)),
                ("ext_sm:txt".to_string(), 4, 4, Arc::clone(&px1)),
                ("bad:entry".to_string(), 4, 4, bad_px),
                ("stock:drive".to_string(), 2, 2, Arc::clone(&px2)),
            ],
        );

        let loaded = load_disk_icon_cache_from(&cache_file);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].0, "ext_sm:txt");
        assert_eq!((loaded[0].1, loaded[0].2), (4, 4));
        assert_eq!(&*loaded[0].3, &*px1);
        assert_eq!(loaded[1].0, "stock:drive");
        assert_eq!((loaded[1].1, loaded[1].2), (2, 2));
        assert_eq!(&*loaded[1].3, &*px2);

        std::fs::write(&cache_file, b"CORRUPT_MAGIC_BYTES").unwrap();
        assert!(load_disk_icon_cache_from(&cache_file).is_empty());

        let mut bad_dim = Vec::new();
        bad_dim.extend_from_slice(ICON_CACHE_MAGIC);
        bad_dim.extend_from_slice(&ICON_CACHE_VERSION.to_le_bytes());
        bad_dim.extend_from_slice(&1u32.to_le_bytes());
        bad_dim.extend_from_slice(&3u16.to_le_bytes());
        bad_dim.extend_from_slice(b"abc");
        bad_dim.extend_from_slice(&4u32.to_le_bytes());
        bad_dim.extend_from_slice(&4u32.to_le_bytes());
        bad_dim.extend_from_slice(&12u32.to_le_bytes());
        bad_dim.extend_from_slice(&[0u8; 12]);
        std::fs::write(&cache_file, &bad_dim).unwrap();
        assert!(load_disk_icon_cache_from(&cache_file).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn iicon_cache_shares_arc_and_dedups_extensions() {
        let _com = init_sta();
        let sentinel: Arc<[u8]> = Arc::from(vec![0xABu8; 16]);
        let calls = AtomicUsize::new(0);
        let first = lookup_or_cache_iicon(987_654, 1, || {
            calls.fetch_add(1, Ordering::Relaxed);
            Some((2, 2, Arc::clone(&sentinel)))
        })
        .unwrap();
        let second = lookup_or_cache_iicon(987_654, 1, || {
            calls.fetch_add(1, Ordering::Relaxed);
            Some((2, 2, Arc::from(vec![0xCDu8; 16])))
        })
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(Arc::ptr_eq(&first.2, &second.2));

        let txt = extract_ext_icon_payload("txt", 48);
        let ini = extract_ext_icon_payload("ini", 48);
        if let (
            Some(IconPayload::Bgra {
                width: wt,
                height: ht,
                pixels: pt,
            }),
            Some(IconPayload::Bgra {
                width: wi,
                height: hi,
                pixels: pi,
            }),
        ) = (txt, ini)
        {
            assert!(wt > 0 && ht > 0);
            assert_eq!(pt.len(), (wt * ht * 4) as usize);
            assert!(wi > 0 && hi > 0);
            assert_eq!(pi.len(), (wi * hi * 4) as usize);
        } else {
            panic!("expected Bgra payload from extract_ext_icon_payload");
        }
    }
}
