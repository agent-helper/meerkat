//! The system's file dialogs: Windows' counterparts of the open panels in `macos`.
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog,
                IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
        },
    },
    core::{HRESULT, HSTRING, Result},
};

/// A file chosen in the system's file picker, titled `message` (the picker has no line
/// for one); a shortcut (`.lnk`) gives the file it points to. Starts in `start`, confirms
/// with `prompt`, and is `None` when cancelled. Modal.
pub fn choose_file(start: Option<&Path>, message: &str, prompt: &str) -> Option<PathBuf> {
    let _com = Com::join();
    // SAFETY: COM stays initialized until the dialog and its objects are released.
    match unsafe { pick_file(start, message, prompt) } {
        Ok(path) => Some(path),
        Err(error) if error.code() == HRESULT::from(ERROR_CANCELLED) => None,
        Err(error) => {
            log::warn!("File picker failed: {error}");
            None
        }
    }
}

unsafe fn pick_file(start: Option<&Path>, message: &str, prompt: &str) -> Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetTitle(&HSTRING::from(message))?;
        dialog.SetOkButtonLabel(&HSTRING::from(prompt))?;
        if let Some(start) = start
            && let Ok(folder) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None)
        {
            dialog.SetFolder(&folder)?;
        }
        dialog.Show(Some(GetActiveWindow()))?;
        path_of(&dialog.GetResult()?)
    }
}

unsafe fn path_of(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let owned = path.to_hstring().to_os_string();
        CoTaskMemFree(Some(path.0 as _));
        Ok(owned.into())
    }
}

/// COM on this thread while held. On the UI thread the window toolkit usually owns the apartment already.
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn join() -> Self {
        // SAFETY: Balanced by the drop below, and only when it succeeds.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self(result.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Pairs with the successful CoInitializeEx in `join`.
            unsafe { CoUninitialize() };
        }
    }
}
