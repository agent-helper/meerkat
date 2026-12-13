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
                Common::COMDLG_FILTERSPEC, FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT,
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
                IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
        },
    },
    core::{HRESULT, HSTRING, Result, w},
};

/// A folder chosen in the system's folder picker, which can also make one; it starts in
/// `start` and confirms with `prompt`. `None` when cancelled. Modal to the active window:
/// the picker is closed on return.
pub fn choose_folder(start: Option<&Path>, prompt: &str) -> Option<PathBuf> {
    let picker = Picker {
        options: FOS_PICKFOLDERS,
        start,
        title: None,
        prompt,
        types: &[],
    };
    picker.run("Folder picker").into_iter().next()
}

/// A file chosen in the system's file picker, titled `message` (the picker has no line
/// for one); a shortcut (`.lnk`) gives the file it points to. Starts in `start`, confirms
/// with `prompt`, and is `None` when cancelled. Modal.
pub fn choose_file(start: Option<&Path>, message: &str, prompt: &str) -> Option<PathBuf> {
    let picker = Picker {
        options: FOS_FILEMUSTEXIST,
        start,
        title: Some(message),
        prompt,
        types: &[],
    };
    picker.run("File picker").into_iter().next()
}

/// The PNG and JPEG images chosen in the system's file picker, several at once, confirmed
/// with `prompt`; none when cancelled. Modal.
pub fn choose_images(prompt: &str) -> Vec<PathBuf> {
    let images = COMDLG_FILTERSPEC {
        pszName: w!("PNG, JPEG"),
        pszSpec: w!("*.png;*.jpg;*.jpeg"),
    };
    choose_image_files(prompt, images)
}

pub fn choose_sprite_frames(prompt: &str) -> Vec<PathBuf> {
    choose_image_files(
        prompt,
        COMDLG_FILTERSPEC {
            pszName: w!("PNG, APNG, GIF"),
            pszSpec: w!("*.png;*.apng;*.gif"),
        },
    )
}

fn choose_image_files(prompt: &str, images: COMDLG_FILTERSPEC) -> Vec<PathBuf> {
    let picker = Picker {
        options: FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT,
        start: None,
        title: None,
        prompt,
        types: &[images],
    };
    picker.run("Image picker")
}

/// One open dialog: what it picks (`options`, on top of file-system items only), where it
/// starts, its title, its confirming button and the file types it offers.
struct Picker<'a> {
    options: FILEOPENDIALOGOPTIONS,
    start: Option<&'a Path>,
    title: Option<&'a str>,
    prompt: &'a str,
    types: &'a [COMDLG_FILTERSPEC],
}

impl Picker<'_> {
    /// What was chosen; nothing when cancelled or when the dialog fails, which `what`
    /// names in the log.
    fn run(&self, what: &str) -> Vec<PathBuf> {
        // Outlives the dialog's objects, all released when `pick` returns.
        let _com = Com::join();
        // SAFETY: COM is initialized on this, the UI thread, while the dialog lives.
        match unsafe { self.pick() } {
            Ok(paths) => paths,
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Vec::new(),
            Err(error) => {
                log::warn!("{what} failed: {error}");
                Vec::new()
            }
        }
    }

    unsafe fn pick(&self) -> Result<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | self.options)?;
            if let Some(title) = self.title {
                dialog.SetTitle(&HSTRING::from(title))?;
            }
            if !self.types.is_empty() {
                dialog.SetFileTypes(self.types)?;
            }
            dialog.SetOkButtonLabel(&HSTRING::from(self.prompt))?;
            // A start gone since opens where the picker was last.
            if let Some(start) = self.start
                && let Ok(folder) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None)
            {
                dialog.SetFolder(&folder)?;
            }
            dialog.Show(Some(GetActiveWindow()))?;
            let chosen = dialog.GetResults()?;
            (0..chosen.GetCount()?)
                .map(|index| path_of(&chosen.GetItemAt(index)?))
                .collect()
        }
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
