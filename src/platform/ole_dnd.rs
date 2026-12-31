use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::Mutex;
use windows::Win32::Foundation::{
    BOOL, COLORREF, DATA_S_SAMEFORMATETC, DV_E_FORMATETC, E_INVALIDARG, E_NOTIMPL, E_POINTER,
    GlobalFree, HANDLE, HGLOBAL, HWND, OLE_E_ADVISENOTSUPPORTED, POINT, POINTL, SIZE, S_FALSE, S_OK,
};
use windows::Win32::Graphics::Gdi::{DeleteObject, GetObjectW, BITMAP, HGDIOBJ};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink,
    IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    CLIPBOARD_FORMAT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
    IDropTarget, IDropTarget_Impl, OleDuplicateData, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, DROPFILES, DragQueryFileW, HDROP, IDragSourceHelper,
    IShellItemImageFactory, SHCreateItemFromParsingName, SHDRAGIMAGE, SHDoDragDrop, SIIGBF_ICONONLY,
};
use windows::core::{implement, Error, HRESULT, PCWSTR};

pub const CF_HDROP_FORMAT: u16 = 15;

pub fn build_hdrop_hglobal(paths: &[PathBuf]) -> Option<HGLOBAL> {
    if paths.is_empty() {
        return None;
    }
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(p.as_os_str().encode_wide());
        wide_list.push(0);
    }
    wide_list.push(0);

    let header_size = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_size + wide_list.len() * 2;
    unsafe {
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) else {
            return None;
        };
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return None;
        }
        let df = ptr as *mut DROPFILES;
        (*df).pFiles = header_size as u32;
        (*df).fWide = true.into();
        std::ptr::copy_nonoverlapping(
            wide_list.as_ptr() as *const u8,
            ptr.add(header_size),
            wide_list.len() * 2,
        );
        let _ = GlobalUnlock(hmem);
        Some(hmem)
    }
}

pub unsafe fn extract_hdrop_paths(data_obj: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP_FORMAT,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let mut paths = Vec::new();
    unsafe {
        let Ok(mut med) = data_obj.GetData(&fmt) else {
            return paths;
        };
        if (med.tymed & TYMED_HGLOBAL.0 as u32) != 0 && !med.u.hGlobal.0.is_null() {
            let hdrop = HDROP(med.u.hGlobal.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len.saturating_add(1) as usize];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..end])));
                }
            }
        }
        ReleaseStgMedium(&mut med);
    }
    paths
}

struct SendFmt(FORMATETC);
unsafe impl Send for SendFmt {}
unsafe impl Sync for SendFmt {}

struct StoredEntry {
    fmt: FORMATETC,
    med: STGMEDIUM,
}
unsafe impl Send for StoredEntry {}
unsafe impl Sync for StoredEntry {}

impl Drop for StoredEntry {
    fn drop(&mut self) {
        unsafe {
            ReleaseStgMedium(&mut self.med);
        }
    }
}

#[implement(IEnumFORMATETC)]
struct VelumEnumFormatEtc {
    formats: Vec<SendFmt>,
    index: AtomicUsize,
}

impl VelumEnumFormatEtc {
    fn new(formats: Vec<FORMATETC>) -> Self {
        Self {
            formats: formats.into_iter().map(SendFmt).collect(),
            index: AtomicUsize::new(0),
        }
    }
}

impl IEnumFORMATETC_Impl for VelumEnumFormatEtc_Impl {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if rgelt.is_null() {
            return E_POINTER;
        }
        if celt > 1 && pceltfetched.is_null() {
            return E_INVALIDARG;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let cur = self.index.load(Ordering::Relaxed);
            if cur >= self.formats.len() {
                break;
            }
            if self
                .index
                .compare_exchange(cur, cur + 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                unsafe {
                    *rgelt.add(fetched as usize) = self.formats[cur].0;
                }
                fetched += 1;
            }
        }
        if !pceltfetched.is_null() {
            unsafe {
                *pceltfetched = fetched;
            }
        }
        if fetched == celt { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> windows_core::Result<()> {
        let cur = self.index.load(Ordering::Relaxed);
        let next = cur.saturating_add(celt as usize);
        if next <= self.formats.len() {
            self.index.store(next, Ordering::Relaxed);
            Ok(())
        } else {
            self.index.store(self.formats.len(), Ordering::Relaxed);
            Err(Error::from_hresult(S_FALSE))
        }
    }

    fn Reset(&self) -> windows_core::Result<()> {
        self.index.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> windows_core::Result<IEnumFORMATETC> {
        let copy = VelumEnumFormatEtc {
            formats: self.formats.iter().map(|f| SendFmt(f.0)).collect(),
            index: AtomicUsize::new(self.index.load(Ordering::Relaxed)),
        };
        Ok(copy.into())
    }
}

#[implement(IDataObject)]
struct VelumDataObject {
    paths: Vec<PathBuf>,
    extras: Mutex<Vec<StoredEntry>>,
}

impl VelumDataObject {
    fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            extras: Mutex::new(Vec::new()),
        }
    }

    fn hdrop_fmt() -> FORMATETC {
        FORMATETC {
            cfFormat: CF_HDROP_FORMAT,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        }
    }
}

impl IDataObject_Impl for VelumDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows_core::Result<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let fmt = unsafe { &*pformatetcin };
        if fmt.cfFormat == CF_HDROP_FORMAT && (fmt.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
            let Some(hmem) = build_hdrop_hglobal(&self.paths) else {
                return Err(Error::from_hresult(DV_E_FORMATETC));
            };
            return Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: hmem },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }
        let guard = self.extras.lock();
        for item in guard.iter() {
            if item.fmt.cfFormat == fmt.cfFormat
                && item.fmt.dwAspect == fmt.dwAspect
                && (item.fmt.tymed & fmt.tymed) != 0
                && (item.med.tymed & TYMED_HGLOBAL.0 as u32) != 0
            {
                unsafe {
                    let dup = OleDuplicateData(
                        HANDLE(item.med.u.hGlobal.0),
                        CLIPBOARD_FORMAT(fmt.cfFormat),
                        GMEM_MOVEABLE,
                    );
                    if !dup.is_invalid() {
                        return Ok(STGMEDIUM {
                            tymed: TYMED_HGLOBAL.0 as u32,
                            u: STGMEDIUM_0 { hGlobal: HGLOBAL(dup.0) },
                            pUnkForRelease: ManuallyDrop::new(None),
                        });
                    }
                }
            }
        }
        Err(Error::from_hresult(DV_E_FORMATETC))
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> windows_core::Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return E_INVALIDARG;
        }
        let fmt = unsafe { &*pformatetc };
        if fmt.cfFormat == CF_HDROP_FORMAT && !self.paths.is_empty() && (fmt.tymed & TYMED_HGLOBAL.0 as u32) != 0 {
            return S_OK;
        }
        let guard = self.extras.lock();
        for item in guard.iter() {
            if item.fmt.cfFormat == fmt.cfFormat
                && item.fmt.dwAspect == fmt.dwAspect
                && (item.fmt.tymed & fmt.tymed) != 0
                && (item.med.tymed & TYMED_HGLOBAL.0 as u32) != 0
            {
                return S_OK;
            }
        }
        DV_E_FORMATETC
    }

    fn GetCanonicalFormatEtc(&self, pformatectin: *const FORMATETC, pformatetcout: *mut FORMATETC) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                if !pformatectin.is_null() {
                    *pformatetcout = *pformatectin;
                }
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, pformatetc: *const FORMATETC, pmedium: *const STGMEDIUM, frelease: BOOL) -> windows_core::Result<()> {
        if pformatetc.is_null() || pmedium.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if !frelease.as_bool() {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let mut fmt = unsafe { *pformatetc };
        fmt.ptd = std::ptr::null_mut();
        let med = unsafe { std::ptr::read(pmedium) };
        let mut guard = self.extras.lock();
        guard.retain(|e| e.fmt.cfFormat != fmt.cfFormat);
        guard.push(StoredEntry { fmt, med });
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows_core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let mut fmts = vec![VelumDataObject::hdrop_fmt()];
        let guard = self.extras.lock();
        for item in guard.iter() {
            if item.fmt.cfFormat != CF_HDROP_FORMAT {
                fmts.push(item.fmt);
            }
        }
        Ok(VelumEnumFormatEtc::new(fmts).into())
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: windows_core::Ref<'_, IAdviseSink>,
    ) -> windows_core::Result<u32> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows_core::Result<()> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }

    fn EnumDAdvise(&self) -> windows_core::Result<IEnumSTATDATA> {
        Err(Error::from_hresult(OLE_E_ADVISENOTSUPPORTED))
    }
}

fn attach_shell_drag_image(path: &Path, data_obj: &IDataObject) {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let Ok(helper): Result<IDragSourceHelper, _> = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) else {
            return;
        };
        let Ok(item): Result<windows::Win32::UI::Shell::IShellItem, _> = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) else {
            return;
        };
        let Ok(factory): Result<IShellItemImageFactory, _> = windows_core::Interface::cast(&item) else {
            return;
        };
        let Ok(hbmp) = factory.GetImage(SIZE { cx: 64, cy: 64 }, SIIGBF_ICONONLY) else {
            return;
        };
        let mut bm = BITMAP::default();
        if GetObjectW(HGDIOBJ(hbmp.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            return;
        }
        let shdi = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: bm.bmWidth,
                cy: bm.bmHeight,
            },
            ptOffset: POINT {
                x: bm.bmWidth / 2,
                y: bm.bmHeight.saturating_sub(8),
            },
            hbmpDragImage: hbmp,
            crColorKey: COLORREF(0xFFFFFFFF),
        };
        if helper.InitializeFromBitmap(&shdi, data_obj).is_err() {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
        }
    }
}

fn is_unc_or_slow_network(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("\\\\") || s.starts_with("//")
}

pub fn start_ole_file_drag(hwnd: HWND, paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let data_obj: IDataObject = VelumDataObject::new(paths.to_vec()).into();
    if !is_unc_or_slow_network(&paths[0]) {
        attach_shell_drag_image(&paths[0], &data_obj);
    }
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    let effect = unsafe {
        SHDoDragDrop(Some(hwnd), &data_obj, None, allowed).unwrap_or(DROPEFFECT(0))
    };
    (effect.0 & DROPEFFECT_MOVE.0) != 0
}

pub trait OleDropCallback {
    fn on_drag_hover(&self, x: i32, y: i32, paths: &[PathBuf], key_flags: u32, allowed: u32) -> u32;
    fn on_drag_leave(&self);
    fn on_drop(&self, x: i32, y: i32, paths: &[PathBuf], key_flags: u32, allowed: u32) -> u32;
}

#[implement(IDropTarget)]
pub struct VelumDropTarget {
    callback: Box<dyn OleDropCallback + Send + Sync>,
    cached_paths: Mutex<Vec<PathBuf>>,
}

impl VelumDropTarget {
    pub fn new(callback: impl OleDropCallback + Send + Sync + 'static) -> Self {
        Self {
            callback: Box::new(callback),
            cached_paths: Mutex::new(Vec::new()),
        }
    }
}

fn pick_drop_effect(allowed: u32, desired: u32) -> u32 {
    if desired == 0 {
        return 0;
    }
    let masked = allowed & desired;
    let chosen = if masked != 0 {
        masked
    } else if (allowed & DROPEFFECT_COPY.0) != 0 {
        DROPEFFECT_COPY.0
    } else if (allowed & DROPEFFECT_MOVE.0) != 0 {
        DROPEFFECT_MOVE.0
    } else if (allowed & DROPEFFECT_LINK.0) != 0 {
        DROPEFFECT_LINK.0
    } else {
        0
    };
    if (chosen & DROPEFFECT_MOVE.0) != 0 {
        DROPEFFECT_MOVE.0
    } else if (chosen & DROPEFFECT_COPY.0) != 0 {
        DROPEFFECT_COPY.0
    } else if (chosen & DROPEFFECT_LINK.0) != 0 {
        DROPEFFECT_LINK.0
    } else {
        0
    }
}

impl IDropTarget_Impl for VelumDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let paths = pdataobj
            .as_ref()
            .map(|d| unsafe { extract_hdrop_paths(d) })
            .unwrap_or_default();
        let allowed = if !pdweffect.is_null() {
            unsafe { (*pdweffect).0 }
        } else {
            DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0
        };
        let eff = self.callback.on_drag_hover(pt.x, pt.y, &paths, grfkeystate.0, allowed);
        *self.cached_paths.lock() = paths;
        if !pdweffect.is_null() {
            unsafe {
                (*pdweffect).0 = pick_drop_effect(allowed, eff);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let allowed = if !pdweffect.is_null() {
            unsafe { (*pdweffect).0 }
        } else {
            DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0
        };
        let eff = {
            let guard = self.cached_paths.lock();
            self.callback.on_drag_hover(pt.x, pt.y, &guard, grfkeystate.0, allowed)
        };
        if !pdweffect.is_null() {
            unsafe {
                (*pdweffect).0 = pick_drop_effect(allowed, eff);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows_core::Result<()> {
        self.cached_paths.lock().clear();
        self.callback.on_drag_leave();
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let mut paths = pdataobj
            .as_ref()
            .map(|d| unsafe { extract_hdrop_paths(d) })
            .unwrap_or_default();
        if paths.is_empty() {
            paths = self.cached_paths.lock().clone();
        }
        self.cached_paths.lock().clear();
        let allowed = if !pdweffect.is_null() {
            unsafe { (*pdweffect).0 }
        } else {
            DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0
        };
        let eff = self.callback.on_drop(pt.x, pt.y, &paths, grfkeystate.0, allowed);
        if !pdweffect.is_null() {
            unsafe {
                (*pdweffect).0 = pick_drop_effect(allowed, eff);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ole_data_object_provides_cf_hdrop() {
        let sample = vec![
            PathBuf::from("C:\\Temp\\alpha.txt"),
            PathBuf::from("C:\\Temp\\beta.png"),
        ];
        let obj: IDataObject = VelumDataObject::new(sample.clone()).into();
        let fmt = VelumDataObject::hdrop_fmt();
        unsafe {
            assert_eq!(obj.QueryGetData(&fmt), S_OK);
            let extracted = extract_hdrop_paths(&obj);
            assert_eq!(extracted, sample);
            let enum_fmt = obj.EnumFormatEtc(DATADIR_GET.0 as u32).unwrap();
            let mut got = [FORMATETC::default(); 2];
            let mut fetched = 0u32;
            assert_eq!(enum_fmt.Next(&mut got, Some(&mut fetched)), S_FALSE);
            assert_eq!(fetched, 1);
            assert_eq!(got[0].cfFormat, CF_HDROP_FORMAT);
        }
    }
}
