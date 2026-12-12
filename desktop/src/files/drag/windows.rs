//! OLE runs a nested message loop during an export. Keep its callbacks independent
//! of GPUI and deliver drops to the browser on the next application tick.
use super::{
    Desktop, FileId, Window,
    receiver::{Receiver, Region},
};
use ::windows::Win32::{
    Foundation::{HWND, POINT, POINTL, S_OK},
    Graphics::Gdi::ScreenToClient,
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL},
        Ole::{
            CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
            RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
        },
        SystemServices::MODIFIERKEYS_FLAGS,
    },
    UI::Shell::*,
};
use ::windows::core::{PCWSTR, Ref, implement};
use gpui::Context;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::Cell,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct WindowsDrag {
    receiver: Rc<Receiver>,
    registered: bool,
    attempted: bool,
}

impl WindowsDrag {
    pub(crate) fn pending(&self) -> bool {
        !self.receiver.drops.borrow().is_empty()
    }
    pub(super) fn take_drops(&self) -> Vec<(FileId, String, Vec<PathBuf>)> {
        self.receiver.drops.take()
    }
    pub(super) fn update(&mut self, w: &Window, regions: Vec<Region>) -> Result<(), String> {
        self.receiver.scale.set(w.scale_factor());
        self.receiver.regions.replace(regions);
        // GPUI's test platform has no native HWND.
        if self.attempted || cfg!(test) {
            return Ok(());
        }
        self.attempted = true;
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(w)
            .map_err(|e| e.to_string())?
            .as_raw()
        else {
            return Err("Missing HWND".into());
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        // GPUI 0.2.2 dereferences CF_HDROP's HGLOBAL as a pointer to an HDROP.
        // Replace its target on this HWND. GPUI revokes the registration on close.
        let target: IDropTarget = FileDropTarget {
            hwnd,
            receiver: self.receiver.clone(),
            has_files: Cell::new(false),
        }
        .into();
        unsafe {
            RevokeDragDrop(hwnd).map_err(|e| e.to_string())?;
            RegisterDragDrop(hwnd, &target).map_err(|e| e.to_string())?;
        }
        self.registered = true;
        Ok(())
    }

    pub(super) fn start(
        &self,
        id: FileId,
        paths: Vec<PathBuf>,
        dir: Arc<tempfile::TempDir>,
        cx: &mut Context<Desktop>,
    ) {
        if !self.registered || self.receiver.exporting.replace(true) {
            return;
        }
        let receiver = self.receiver.clone();
        // SHDoDragDrop can dispatch paint, input and close events. No view, app
        // or window borrow may be alive when entering the Shell.
        cx.spawn(async move |view, cx| {
            let active = view
                .read_with(cx, |s, _| {
                    s.dialog.is_none()
                        && s.files.get(&id).is_some_and(|tab| {
                            s.workspace.visible_tabs().contains(&tab.tab)
                                && s.shown_files(tab.tab) == Some(id)
                                && tab.dragged
                                && tab.outgoing.owns(&dir)
                        })
                })
                .unwrap_or(false);
            let result = if active { export(paths) } else { Ok(false) };
            receiver.exporting.set(false);
            let _ = view.update(cx, |s, cx| {
                if let Some(tab) = s.files.get_mut(&id)
                    && tab.outgoing.owns(&dir)
                {
                    tab.outgoing.complete(result, &mut tab.error);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[implement(IDropTarget)]
struct FileDropTarget {
    hwnd: HWND,
    receiver: Rc<Receiver>,
    has_files: Cell<bool>,
}

fn file_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as _,
    }
}

impl FileDropTarget {
    fn destination(&self, pt: &POINTL, allowed: DROPEFFECT) -> Option<(FileId, String)> {
        if !self.has_files.get() || !allowed.contains(DROPEFFECT_COPY) {
            return None;
        }
        let mut pos = POINT { x: pt.x, y: pt.y };
        if !unsafe { ScreenToClient(self.hwnd, &mut pos) }.as_bool() {
            return None;
        }
        self.receiver.destination(pos.x, pos.y)
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for FileDropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.has_files.set(
            !self.receiver.exporting.get()
                && data
                    .as_ref()
                    .is_some_and(|d| unsafe { d.QueryGetData(&file_format()) } == S_OK),
        );
        self.DragOver(keys, pt, effect)
    }

    fn DragOver(
        &self,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        if let Some(effect) = unsafe { effect.as_mut() } {
            *effect = if self.destination(pt, *effect).is_some() {
                DROPEFFECT_COPY
            } else {
                DROPEFFECT_NONE
            };
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows_core::Result<()> {
        self.has_files.set(false);
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return Ok(());
        };
        let target = self.destination(pt, *effect);
        self.has_files.set(false);
        *effect = DROPEFFECT_NONE;
        if let Some((id, folder)) = target
            && let Some(paths) = data.as_ref().and_then(file_paths)
        {
            self.receiver.drops.borrow_mut().push((id, folder, paths));
            *effect = DROPEFFECT_COPY;
            crate::cadence::wake();
        }
        Ok(())
    }
}

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn file_paths(data: &IDataObject) -> Option<Vec<PathBuf>> {
    // CF_HDROP is the handle itself. The storage belongs to the medium until
    // ReleaseStgMedium, including when any one file fails validation.
    unsafe {
        let medium = Medium(data.GetData(&file_format()).ok()?);
        if medium.0.tymed != TYMED_HGLOBAL.0 as u32 || medium.0.u.hGlobal.is_invalid() {
            return None;
        }
        let drop = HDROP(medium.0.u.hGlobal.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        if count == 0 {
            return None;
        }
        let mut paths = Vec::new();
        for i in 0..count {
            let len = DragQueryFileW(drop, i, None);
            if !(1..=32767).contains(&len) {
                return None;
            }
            let mut buf = vec![0; len as usize + 1];
            if DragQueryFileW(drop, i, Some(&mut buf)) != len {
                return None;
            }
            let path = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
            if !path.is_absolute() || path.to_str().is_none() {
                return None;
            }
            paths.push(path);
        }
        Some(paths)
    }
}

fn export(paths: Vec<PathBuf>) -> Result<bool, String> {
    let held =
        || unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(1) } < 0;
    if !held() {
        return Ok(false);
    }
    let data = shell_files(paths)?;
    if !held() {
        return Ok(false);
    }
    // Let the Shell provide its own drag image without sending DI_GETDRAGIMAGE to GPUI.
    let effect =
        unsafe { SHDoDragDrop(None, &data, None, DROPEFFECT_COPY) }.map_err(|e| e.to_string())?;
    Ok(effect.contains(DROPEFFECT_COPY))
}

fn shell_files(paths: Vec<PathBuf>) -> Result<IDataObject, String> {
    unsafe {
        let mut ids = Vec::new();
        for path in paths {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let id = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            if id.is_null() {
                for id in ids {
                    ILFree(Some(id));
                }
                return Err(format!("Cannot drag {}", path.display()));
            }
            ids.push(id.cast_const());
        }
        let array = SHCreateShellItemArrayFromIDLists(&ids);
        for id in ids {
            ILFree(Some(id));
        }
        array
            .and_then(|a| a.BindToHandler(None, &BHID_DataObject))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[test]
fn shell_data_round_trips_hdrop_handles_and_unicode_paths() {
    use ::windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    // This uses the Shell without starting an interactive drag.
    unsafe { OleInitialize(None) }.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.txt"), dir.path().join("테스트 파일.txt")];
    for path in &paths {
        std::fs::write(path, b"text").unwrap();
    }
    for n in [1, 2] {
        let data = shell_files(paths[..n].to_vec()).unwrap();
        // Each GetData owns its medium independently.
        for _ in 0..2 {
            assert_eq!(file_paths(&data).unwrap(), paths[..n]);
        }
    }
    unsafe { OleUninitialize() };
}
