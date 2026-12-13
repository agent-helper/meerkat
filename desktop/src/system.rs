//! Operating-system integration offered in Settings. The OS owns these settings:
//! users can change them outside Meerkat, so nothing here is saved in the config.
#[cfg(target_os = "macos")]
mod notifications;
#[cfg(target_os = "macos")]
pub use notifications::notify_attention;
#[cfg(windows)]
mod windows_notifications;
#[cfg(windows)]
pub use windows_notifications::notify_attention;

#[cfg(any(target_os = "macos", windows))]
fn notice_presentation(
    kind: meerkat_protocol::view::NoticeKind,
    locale: meerkat_presentation::language::Locale,
    sound: bool,
) -> Option<(&'static str, bool)> {
    use meerkat_protocol::view::NoticeKind;
    let (title, waiting) = match kind {
        NoticeKind::Approval => (locale.text("Approval needed", "等待审批"), true),
        NoticeKind::Input => (locale.text("Input needed", "等待回答"), true),
        NoticeKind::Completed => (locale.text("Session completed", "会话已完成"), false),
        NoticeKind::Failed => (locale.text("Session failed", "会话失败"), false),
        NoticeKind::Unknown(_) => return None,
    };
    Some((title, waiting && sound))
}

use meerkat_presentation::paths::display_path;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItem {
    Enabled,
    Disabled,
    /// Registered, but the user must allow it in System Settings → General → Login Items
    /// (macOS), or switch it back on in Settings → Apps → Startup (Windows).
    RequiresApproval,
    Unavailable(Unavailable),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// Bare binaries (development runs) have no bundle for macOS to launch.
    #[cfg(target_os = "macos")]
    NotBundled,
    /// Windows cannot locate the running executable to register.
    #[cfg(target_os = "windows")]
    NotFound,
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItemRequest {
    Refresh,
    Set(bool),
}

pub use platform::{
    login_item, open_folder, open_login_item_settings, open_notification_settings, set_login_item,
};

/// Writes `code` to a temporary file and opens it in `editor`, else the first code editor
/// found. Blocking: call from a background thread.
pub fn open_in_editor(language: &str, code: &str, editor: Option<Editor>) -> Result<(), String> {
    let path = snippet_in(
        &std::env::temp_dir().join("meerkat-snippets"),
        language,
        code,
    )?;
    platform::open_with_editor(editor, &path, None)
}

/// The code editors offered where installed, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Editor {
    VsCode,
    Cursor,
    Windsurf,
    Zed,
    SublimeText,
    NotepadPlusPlus,
    Xcode,
    /// The one the system ships (TextEdit, Notepad): offered when no other is installed.
    System,
}
impl Editor {
    pub const ALL: [Self; 8] = [
        Self::VsCode,
        Self::Cursor,
        Self::Windsurf,
        Self::Zed,
        Self::SublimeText,
        Self::NotepadPlusPlus,
        Self::Xcode,
        Self::System,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::VsCode => "VS Code",
            Self::Cursor => "Cursor",
            Self::Windsurf => "Windsurf",
            Self::Zed => "Zed",
            Self::SublimeText => "Sublime Text",
            Self::NotepadPlusPlus => "Notepad++",
            Self::Xcode => "Xcode",
            Self::System if cfg!(target_os = "windows") => "Notepad",
            Self::System => "TextEdit",
        }
    }
}

/// What the side panel's Open menu opens a file with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opener {
    Editor(Editor),
    DefaultApp,
    Terminal,
    Reveal,
}
impl Opener {
    /// How the config names it.
    pub fn key(self) -> &'static str {
        match self {
            Self::Editor(Editor::VsCode) => "vscode",
            Self::Editor(Editor::Cursor) => "cursor",
            Self::Editor(Editor::Windsurf) => "windsurf",
            Self::Editor(Editor::Zed) => "zed",
            Self::Editor(Editor::SublimeText) => "sublime-text",
            Self::Editor(Editor::NotepadPlusPlus) => "notepad-plus-plus",
            Self::Editor(Editor::Xcode) => "xcode",
            Self::Editor(Editor::System) => "system-editor",
            Self::DefaultApp => "default-app",
            Self::Terminal => "terminal",
            Self::Reveal => "reveal",
        }
    }
    /// The opener the config names so; none for a key this version does not know.
    pub fn from_key(key: &str) -> Option<Self> {
        Editor::ALL
            .map(Self::Editor)
            .into_iter()
            .chain([Self::DefaultApp, Self::Terminal, Self::Reveal])
            .find(|opener| opener.key() == key)
    }
}

/// What the side panel opens outside meerkat. None of it runs or installs the file: the
/// link may come from an Agent that read untrusted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOpen {
    /// In `editor`, else the first code editor found; at `line` where it takes one.
    Editor {
        editor: Option<Editor>,
        path: String,
        line: Option<usize>,
    },
    /// A terminal in the folder, or in the one holding the file; never the file itself,
    /// which a terminal would run.
    Terminal(String),
    /// Selects it in Finder (Explorer on Windows); never opens it.
    Reveal(String),
    /// Images and documents only (see [`views_by_default`]): their default app views them.
    DefaultApp(String),
}
impl FileOpen {
    pub fn new(opener: Opener, path: String, line: Option<usize>) -> Self {
        match opener {
            Opener::Editor(editor) => Self::Editor {
                editor: Some(editor),
                path,
                line,
            },
            Opener::DefaultApp => Self::DefaultApp(path),
            Opener::Terminal => Self::Terminal(path),
            Opener::Reveal => Self::Reveal(path),
        }
    }
}

/// Opens a previewed file as `open` says. Blocking: call from a background thread.
pub fn open_file(open: &FileOpen) -> Result<(), String> {
    match open {
        FileOpen::Editor { editor, path, line } => {
            // An editor's command line reads a relative path starting with `-` as a flag.
            let path = Path::new(path);
            if !path.is_absolute() {
                return Err(format!("Not an absolute path: {}", display_path(path)));
            }
            platform::open_with_editor(*editor, path, *line)
        }
        FileOpen::Terminal(path) => platform::open_terminal(&terminal_folder(Path::new(path))?),
        FileOpen::Reveal(path) => platform::reveal(Path::new(path)),
        FileOpen::DefaultApp(path) => platform::open_with_default_app(&viewable(Path::new(path))?),
    }
}

/// Documents, besides images, that their default app views: no script, app or installer.
const DOCUMENTS: &[&str] = &[
    "md", "markdown", "txt", "log", "json", "csv", "tsv", "xml", "yaml", "yml", "toml", "html",
    "htm", "pdf", "svg", "rtf",
];

/// Whether the default app for a file of this name views it rather than runs it.
pub fn views_by_default(path: &Path) -> bool {
    let document = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| DOCUMENTS.contains(&extension.to_ascii_lowercase().as_str()));
    document || meerkat_presentation::paths::is_image(path)
}

/// The file behind `path` when its default app views it; any other file may run when
/// opened, whatever the link to it is called.
fn viewable(path: &Path) -> Result<PathBuf, String> {
    let real = std::fs::canonicalize(path)
        .map_err(|error| format!("Cannot open {}: {error}", display_path(path)))?;
    if real.is_file() && views_by_default(&real) {
        Ok(real)
    } else {
        Err(format!("Not an image or document: {}", display_path(path)))
    }
}

/// The folder a terminal opens in for `path`: it, when a folder, else the one holding it.
/// Never a file, which a terminal runs, nor a package such as an app, a file to the system.
fn terminal_folder(path: &Path) -> Result<PathBuf, String> {
    let mut folder = std::fs::canonicalize(path)
        .map_err(|error| format!("Cannot open {}: {error}", display_path(path)))?;
    while !folder.is_dir() || platform::is_package(&folder) {
        folder = folder
            .parent()
            .ok_or_else(|| format!("No folder holds {}", display_path(path)))?
            .to_path_buf();
    }
    Ok(folder)
}

/// Side, in pixels, of the app icons [`apps`] draws.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub const ICON_PIXELS: u32 = 64;

/// An app the side panel's Open menu offers, with the icon the system shows for it.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub opener: Opener,
    /// [`ICON_PIXELS`] square when the system can read it.
    pub icon: Option<image::RgbaImage>,
}

/// The apps the side panel's Open menu offers: the code editors installed, in
/// [`Editor::ALL`]'s order and the system's only when no other is, then the default app and
/// a terminal. Blocking: asks the system and draws icons; call from a background thread.
pub fn apps() -> Vec<App> {
    let found = |editor| Some((Opener::Editor(editor), Some(platform::editor_app(editor)?)));
    let mut apps: Vec<_> = Editor::ALL[..Editor::ALL.len() - 1]
        .iter()
        .filter_map(|&editor| found(editor))
        .collect();
    if apps.is_empty() {
        apps.extend(found(Editor::System));
    }
    apps.push((Opener::DefaultApp, platform::default_app_icon_source()));
    apps.push((Opener::Terminal, platform::terminal_app()));
    apps.into_iter()
        .map(|(opener, app)| App {
            opener,
            icon: app.and_then(|app| platform::icon(&app)),
        })
        .collect()
}

/// The first editor in [`Editor::ALL`] that `find` finds, and what it found.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn first_editor<T>(find: impl Fn(Editor) -> Option<T>) -> Option<(Editor, T)> {
    Editor::ALL
        .into_iter()
        .find_map(|editor| Some((editor, find(editor)?)))
}

/// The command-line tool inside the macOS app of `editor` that opens a file at a line, and
/// how it takes the line. VS Code's `vscode://file` URLs would ask before every open.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn line_tool(editor: Editor, app: &Path) -> Option<(PathBuf, Goto)> {
    let (tool, goto) = match editor {
        Editor::VsCode => ("Contents/Resources/app/bin/code", Goto::Flag),
        Editor::Cursor => ("Contents/Resources/app/bin/cursor", Goto::Flag),
        Editor::Windsurf => ("Contents/Resources/app/bin/windsurf", Goto::Flag),
        Editor::Zed => ("Contents/MacOS/cli", Goto::Suffix),
        Editor::SublimeText => ("Contents/SharedSupport/bin/subl", Goto::Suffix),
        Editor::Xcode => ("Contents/Developer/usr/bin/xed", Goto::Line),
        Editor::NotepadPlusPlus | Editor::System => return None,
    };
    Some((app.join(tool), goto))
}

/// How an editor is told the line to open a file at.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goto {
    /// `--goto path:line` (VS Code and its forks).
    Flag,
    /// `path:line` (Sublime Text, Zed).
    Suffix,
    /// `--line line path` (Xcode's `xed`).
    Line,
    /// `-nline path` (Notepad++).
    NotepadPlusPlus,
    /// The editor takes none.
    None,
}

/// The arguments that open `path` at `line` in an editor that takes it as `goto` says.
fn editor_args(goto: Goto, path: &Path, line: Option<usize>) -> Vec<std::ffi::OsString> {
    let at = |line| format!("{}:{line}", path.display()).into();
    match (goto, line) {
        (Goto::Flag, Some(line)) => vec!["--goto".into(), at(line)],
        (Goto::Suffix, Some(line)) => vec![at(line)],
        (Goto::Line, Some(line)) => vec!["--line".into(), line.to_string().into(), path.into()],
        (Goto::NotepadPlusPlus, Some(line)) => vec![format!("-n{line}").into(), path.into()],
        _ => vec![path.into()],
    }
}

/// Whether a StartupApproved value starting with `flags` says its Run entry was switched
/// off: an odd byte (3 when Task Manager switches it off, 2 when back on).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn startup_switched_off(flags: u8) -> bool {
    flags & 1 == 1
}

/// `folder/<content hash>.<extension>`: the same code reuses its file.
fn snippet_in(folder: &Path, language: &str, code: &str) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut hasher);
    let extension = meerkat_presentation::highlight::extension(language);
    let path = folder.join(format!("{:016x}.{extension}", hasher.finish()));
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(&path, format!("{code}\n")))
        .map_err(|error| format!("Cannot write {}: {error}", display_path(&path)))?;
    Ok(path)
}

/// A fresh `--config-dir` has no folder until the first save.
fn prepare_folder(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path)
        .map_err(|error| format!("Cannot open {}: {error}", display_path(path)))
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Editor, LoginItem, Unavailable};
    use meerkat_presentation::paths::display_path;
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSString, NSURL};
    use objc2_service_management::{SMAppService, SMAppServiceStatus};
    use std::path::{Path, PathBuf};

    pub(super) fn app_bundle() -> Option<objc2::rc::Retained<NSBundle>> {
        use objc2::{ClassType, msg_send};
        // SAFETY: +mainBundle returns an NSBundle object, or nil for some bare executables.
        let bundle: Option<objc2::rc::Retained<NSBundle>> =
            unsafe { msg_send![NSBundle::class(), mainBundle] };
        bundle.filter(|b| {
            b.bundleIdentifier().is_some() && b.bundlePath().to_string().ends_with(".app")
        })
    }

    pub fn login_item() -> LoginItem {
        if app_bundle().is_none() {
            return LoginItem::Unavailable(Unavailable::NotBundled);
        }
        // SAFETY: Read-only status query for this process's own bundle.
        from_status(unsafe { SMAppService::mainAppService().status() })
    }

    /// Background Task Management reports NotFound for a bundle it has never
    /// registered; registering from that state works, so it is merely disabled.
    pub(super) fn from_status(status: SMAppServiceStatus) -> LoginItem {
        match status {
            SMAppServiceStatus::Enabled => LoginItem::Enabled,
            SMAppServiceStatus::RequiresApproval => LoginItem::RequiresApproval,
            _ => LoginItem::Disabled,
        }
    }

    pub fn set_login_item(enabled: bool) -> Result<(), String> {
        if app_bundle().is_none() {
            return Err("Launch at login requires a macOS app bundle".into());
        }
        // SAFETY: Registers or removes this process's own bundle as a login item.
        let result = unsafe {
            let service = SMAppService::mainAppService();
            if enabled {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
        };
        result.map_err(|error| error.localizedDescription().to_string())
    }

    pub fn open_login_item_settings() {
        // SAFETY: Opens System Settings; no arguments or state.
        unsafe { SMAppService::openSystemSettingsLoginItems() };
    }

    /// System Settings → Notifications.
    pub fn open_notification_settings() -> Result<(), String> {
        run(
            std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension"),
            "notification settings",
        )
    }

    pub fn open_folder(path: &Path) -> Result<(), String> {
        super::prepare_folder(path)?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        NSWorkspace::sharedWorkspace()
            .openURL(&url)
            .then_some(())
            .ok_or_else(|| format!("Cannot open {}", display_path(path)))
    }

    /// The bundle ids an editor ships under, newest first.
    pub(super) fn bundle_ids(editor: Editor) -> &'static [&'static str] {
        match editor {
            Editor::VsCode => &["com.microsoft.VSCode"],
            Editor::Cursor => &["com.todesktop.230313mzl4w4u92"],
            Editor::Windsurf => &["com.exafunction.windsurf"],
            Editor::Zed => &["dev.zed.Zed"],
            Editor::SublimeText => &["com.sublimetext.4", "com.sublimetext.3"],
            Editor::NotepadPlusPlus => &[],
            Editor::Xcode => &["com.apple.dt.Xcode"],
            Editor::System => &["com.apple.TextEdit"],
        }
    }

    /// Where Launch Services finds the app of this bundle id.
    fn app_of(bundle_id: &str) -> Option<PathBuf> {
        let url = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
        Some(PathBuf::from(url.path()?.to_string()))
    }

    pub fn editor_app(editor: Editor) -> Option<PathBuf> {
        bundle_ids(editor).iter().find_map(|id| app_of(id))
    }

    /// Finder's: Finder shows what a file's default app is.
    pub fn default_app_icon_source() -> Option<PathBuf> {
        app_of("com.apple.finder")
    }

    pub fn terminal_app() -> Option<PathBuf> {
        app_of("com.apple.Terminal")
    }

    /// The icon Finder shows for `app`, drawn [`ICON_PIXELS`](super::ICON_PIXELS) square.
    pub fn icon(app: &Path) -> Option<image::RgbaImage> {
        use objc2::AnyThread;
        use objc2_app_kit::{
            NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace,
            NSGraphicsContext,
        };
        use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};
        let image =
            NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&app.to_string_lossy()));
        let side = super::ICON_PIXELS as isize;
        // SAFETY: No planes: the rep allocates its own pixels, RGBA at 8 bits a sample.
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                side,
                side,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }?;
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        // The current context is this thread's own.
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        let size = NSSize::new(side as f64, side as f64);
        image.drawInRect_fromRect_operation_fraction(
            NSRect::new(NSPoint::ZERO, size),
            NSRect::ZERO,
            NSCompositingOperation::Copy,
            1.,
        );
        context.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
        // SAFETY: No properties.
        let png = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }?;
        image::load_from_memory(&png.to_vec())
            .ok()
            .map(|image| image.to_rgba8())
    }

    /// An app, a bundle or another folder Finder shows as one file.
    pub fn is_package(path: &Path) -> bool {
        NSWorkspace::sharedWorkspace()
            .isFilePackageAtPath(&NSString::from_str(&path.to_string_lossy()))
    }

    /// Named explicitly: the default app for `.py` or `.command` may run the file instead.
    /// At `line` where the editor takes one.
    pub fn open_with_editor(
        editor: Option<Editor>,
        path: &Path,
        line: Option<usize>,
    ) -> Result<(), String> {
        let (editor, app) = match editor {
            Some(editor) => (
                editor,
                editor_app(editor).ok_or_else(|| format!("{} is not installed", editor.name()))?,
            ),
            None => {
                super::first_editor(editor_app).ok_or("No code editor found, not even TextEdit")?
            }
        };
        let what = format!("{} in {}", path.display(), app.display());
        let tool = super::line_tool(editor, &app).filter(|(tool, _)| tool.is_file());
        match (line, tool) {
            (Some(line), Some((tool, goto))) => run(
                std::process::Command::new(tool).args(super::editor_args(goto, path, Some(line))),
                &what,
            ),
            _ => run(
                std::process::Command::new("open")
                    .arg("-a")
                    .arg(&app)
                    .arg(path),
                &what,
            ),
        }
    }

    /// Terminal opens a new window in a folder it is given.
    pub fn open_terminal(folder: &Path) -> Result<(), String> {
        let what = format!("{} in Terminal", folder.display());
        run(
            std::process::Command::new("open")
                .args(["-b", "com.apple.Terminal"])
                .arg(folder),
            &what,
        )
    }

    /// `open -R`: selected in Finder, an app or package included, never launched.
    pub fn reveal(path: &Path) -> Result<(), String> {
        let what = path.display().to_string();
        run(
            std::process::Command::new("open").arg("-R").arg(path),
            &what,
        )
    }

    pub fn open_with_default_app(path: &Path) -> Result<(), String> {
        let what = path.display().to_string();
        run(std::process::Command::new("open").arg(path), &what)
    }

    /// Runs `command`, which opens something; `what` names it in the error.
    fn run(command: &mut std::process::Command, what: &str) -> Result<(), String> {
        let output = command
            .output()
            .map_err(|error| format!("Cannot open {what}: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("Cannot open {what}: {}", stderr.trim()))
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{Editor, Goto, LoginItem, Unavailable};
    use meerkat_presentation::paths::display_path;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager and Settings → Apps → Startup record a Run entry switched off.
    const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const VALUE_NAME: &str = "Meerkat";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// The Run entry for this executable; a moved executable counts as disabled.
    fn command() -> Result<Vec<u16>, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("Cannot locate Meerkat executable: {error}"))?;
        Ok(wide(&format!("\"{}\"", executable.display())))
    }

    pub fn login_item() -> LoginItem {
        let Ok(expected) = command() else {
            return LoginItem::Unavailable(Unavailable::NotFound);
        };
        let mut value = vec![0u16; expected.len() + 1];
        let mut size = (value.len() * 2) as u32;
        let (key, name) = (wide(RUN_KEY), wide(VALUE_NAME));
        // SAFETY: NUL-terminated names; `size` is the byte length of `value`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let length = size as usize / 2;
        if status != ERROR_SUCCESS || value[..length] != expected[..] {
            LoginItem::Disabled
        } else if switched_off() {
            LoginItem::RequiresApproval
        } else {
            LoginItem::Enabled
        }
    }

    /// Whether the person switched the Run entry off outside Meerkat: its StartupApproved
    /// value then starts with an odd byte. No value, as before any switching, means on.
    fn switched_off() -> bool {
        let mut data = [0u8; 64];
        let mut size = data.len() as u32;
        let (key, name) = (wide(APPROVED_KEY), wide(VALUE_NAME));
        // SAFETY: NUL-terminated names; `size` is the byte length of `data`.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_BINARY,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        status == ERROR_SUCCESS && size > 0 && super::startup_switched_off(data[0])
    }

    pub fn set_login_item(enabled: bool) -> Result<(), String> {
        let (key, name) = (wide(RUN_KEY), wide(VALUE_NAME));
        let status = if enabled {
            let command = command()?;
            // SAFETY: NUL-terminated names and REG_SZ data including its terminator.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    command.as_ptr().cast(),
                    (command.len() * 2) as u32,
                )
            }
        } else {
            // SAFETY: NUL-terminated names.
            match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                status => status,
            }
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(status as i32).to_string())
        }
    }

    /// Settings → Apps → Startup, where a switched-off entry is switched back on.
    pub fn open_login_item_settings() {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let (verb, page) = (wide("open"), wide("ms-settings:startupapps"));
        // SAFETY: NUL-terminated strings; no parent window, parameters or directory.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                page.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Above 32 is success; below, an error code.
        if result as isize <= 32 {
            log::warn!(
                "Cannot open Startup apps settings (error {})",
                result as isize
            );
        }
    }

    /// Settings → System → Notifications.
    pub fn open_notification_settings() -> Result<(), String> {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let (verb, page) = (wide("open"), wide("ms-settings:notifications"));
        // SAFETY: NUL-terminated strings; no parent window, parameters or directory.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                page.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Above 32 is success; below, an error code.
        if result as isize <= 32 {
            return Err(format!(
                "Cannot open notification settings (error {})",
                result as isize
            ));
        }
        Ok(())
    }

    pub fn open_folder(path: &Path) -> Result<(), String> {
        super::prepare_folder(path)?;
        let mut child = std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .map_err(|error| format!("Cannot open {}: {error}", display_path(path)))?;
        // Reap Explorer's short-lived launcher instead of leaving a zombie handle.
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Code editors by where their installers put them, under an environment variable's
    /// folder. Notepad, which ships with Windows, has no entry.
    const EDITORS: &[(Editor, &str, &str, Goto)] = &[
        (
            Editor::VsCode,
            "LOCALAPPDATA",
            r"Programs\Microsoft VS Code\Code.exe",
            Goto::Flag,
        ),
        (
            Editor::VsCode,
            "ProgramFiles",
            r"Microsoft VS Code\Code.exe",
            Goto::Flag,
        ),
        (
            Editor::Cursor,
            "LOCALAPPDATA",
            r"Programs\cursor\Cursor.exe",
            Goto::Flag,
        ),
        (
            Editor::Windsurf,
            "LOCALAPPDATA",
            r"Programs\Windsurf\Windsurf.exe",
            Goto::Flag,
        ),
        (
            Editor::SublimeText,
            "ProgramFiles",
            r"Sublime Text\sublime_text.exe",
            Goto::Suffix,
        ),
        (
            Editor::SublimeText,
            "ProgramFiles",
            r"Sublime Text 3\sublime_text.exe",
            Goto::Suffix,
        ),
        (
            Editor::NotepadPlusPlus,
            "ProgramFiles",
            r"Notepad++\notepad++.exe",
            Goto::NotepadPlusPlus,
        ),
        (
            Editor::NotepadPlusPlus,
            "ProgramFiles(x86)",
            r"Notepad++\notepad++.exe",
            Goto::NotepadPlusPlus,
        ),
    ];

    /// The executable of `editor`, and how it takes a line.
    fn installed(editor: Editor) -> Option<(PathBuf, Goto)> {
        if editor == Editor::System {
            let exe = windows_file(r"System32\notepad.exe").unwrap_or_else(|| "notepad.exe".into());
            return Some((exe, Goto::None));
        }
        EDITORS
            .iter()
            .filter(|entry| entry.0 == editor)
            .find_map(|&(_, folder, relative, goto)| {
                let exe = Path::new(&std::env::var_os(folder)?).join(relative);
                exe.is_file().then_some((exe, goto))
            })
    }

    pub fn editor_app(editor: Editor) -> Option<PathBuf> {
        installed(editor).map(|(exe, _)| exe)
    }

    pub fn default_app_icon_source() -> Option<PathBuf> {
        windows_file("explorer.exe")
    }

    pub fn terminal_app() -> Option<PathBuf> {
        windows_file(r"System32\cmd.exe")
    }

    fn windows_file(relative: &str) -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os("SystemRoot")?).join(relative);
        path.is_file().then_some(path)
    }

    /// Extracts the first icon resource at the size used by the Open menu.
    pub fn icon(app: &Path) -> Option<image::RgbaImage> {
        use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
        use windows_sys::Win32::{
            Foundation::S_OK,
            UI::{Shell::SHDefExtractIconW, WindowsAndMessaging::DestroyIcon},
        };

        let path: Vec<u16> = app.as_os_str().encode_wide().chain([0]).collect();
        let mut handle = null_mut();
        // SAFETY: The terminated path and the output slot live through extraction.
        let result = unsafe {
            SHDefExtractIconW(
                path.as_ptr(),
                0,
                0,
                &mut handle,
                null_mut(),
                super::ICON_PIXELS,
            )
        };
        if result != S_OK || handle.is_null() {
            return None;
        }
        let image = icon_pixels(windows::Win32::UI::WindowsAndMessaging::HICON(handle));
        // SAFETY: A successful extraction transfers ownership of the icon to this caller.
        unsafe { DestroyIcon(handle) };
        image
    }

    fn icon_pixels(
        icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    ) -> Option<image::RgbaImage> {
        use std::ptr::null;
        use windows::Win32::{
            Graphics::Imaging::{
                CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
                WICConvertBitmapSource,
            },
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        };

        let _com = crate::windows_file_dialog::Com::join();
        let size = super::ICON_PIXELS;
        let mut pixels = vec![0; (size * size * 4) as usize];
        // SAFETY: COM objects stay on this thread. The icon remains live and the slice can
        // hold the full bitmap after checking its size.
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let bitmap = factory.CreateBitmapFromHICON(icon).ok()?;
            let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &bitmap).ok()?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height).ok()?;
            if (width, height) != (size, size) {
                return None;
            }
            source.CopyPixels(null(), size * 4, &mut pixels).ok()?;
        }
        image::RgbaImage::from_raw(size, size, pixels)
    }

    pub fn is_package(_path: &Path) -> bool {
        false
    }

    /// Named explicitly: the default app for `.py` or `.cmd` may run the file instead. At
    /// `line` where the editor takes one; Notepad opens at the top. Not verified yet.
    pub fn open_with_editor(
        editor: Option<Editor>,
        path: &Path,
        line: Option<usize>,
    ) -> Result<(), String> {
        let (exe, goto) = match editor {
            Some(editor) => {
                installed(editor).ok_or_else(|| format!("{} is not installed", editor.name()))?
            }
            None => super::first_editor(installed)
                .map(|(_, found)| found)
                .ok_or("No code editor found")?,
        };
        spawn(
            std::process::Command::new(exe).args(super::editor_args(goto, path, line)),
            path,
        )
    }

    /// A console of its own in `folder`, which Windows Terminal hosts where it is the
    /// default. Not verified yet.
    pub fn open_terminal(folder: &Path) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        spawn(
            std::process::Command::new("cmd.exe")
                .current_dir(folder)
                .creation_flags(CREATE_NEW_CONSOLE),
            folder,
        )
    }

    /// Selected in Explorer, not opened. Not verified yet.
    pub fn reveal(path: &Path) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        // Explorer reads `/select,` and the quoted path as one argument.
        let select = format!("/select,\"{}\"", path.display());
        spawn(std::process::Command::new("explorer").raw_arg(select), path)
    }

    /// Not verified yet.
    pub fn open_with_default_app(path: &Path) -> Result<(), String> {
        spawn(std::process::Command::new("explorer").arg(path), path)
    }

    fn spawn(command: &mut std::process::Command, path: &Path) -> Result<(), String> {
        let mut child = command
            .spawn()
            .map_err(|error| format!("Cannot open {}: {error}", display_path(path)))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::{Editor, LoginItem, Unavailable};
    use meerkat_presentation::paths::display_path;
    use std::path::{Path, PathBuf};

    pub fn login_item() -> LoginItem {
        LoginItem::Unavailable(Unavailable::Unsupported)
    }

    pub fn set_login_item(_enabled: bool) -> Result<(), String> {
        Err("Launch at login is not supported on this platform".into())
    }

    pub fn open_login_item_settings() {}

    pub fn open_notification_settings() -> Result<(), String> {
        Err("Notification settings are not available on this platform".into())
    }

    pub fn open_folder(path: &Path) -> Result<(), String> {
        Err(format!(
            "Cannot open {} on this platform",
            display_path(path)
        ))
    }

    pub fn editor_app(_editor: Editor) -> Option<PathBuf> {
        None
    }

    pub fn default_app_icon_source() -> Option<PathBuf> {
        None
    }

    pub fn terminal_app() -> Option<PathBuf> {
        None
    }

    pub fn icon(_app: &Path) -> Option<image::RgbaImage> {
        None
    }

    pub fn is_package(_path: &Path) -> bool {
        false
    }

    pub fn open_with_editor(
        _editor: Option<Editor>,
        path: &Path,
        _line: Option<usize>,
    ) -> Result<(), String> {
        Err(format!(
            "Cannot open {} on this platform",
            display_path(path)
        ))
    }

    pub fn open_terminal(folder: &Path) -> Result<(), String> {
        Err(format!(
            "Cannot open {} on this platform",
            display_path(folder)
        ))
    }

    pub fn reveal(path: &Path) -> Result<(), String> {
        Err(format!(
            "Cannot show {} on this platform",
            display_path(path)
        ))
    }

    pub fn open_with_default_app(path: &Path) -> Result<(), String> {
        Err(format!(
            "Cannot open {} on this platform",
            display_path(path)
        ))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn unbundled_processes_cannot_launch_at_login() {
        // Test binaries are bare executables, like `cargo run`; this never registers anything.
        assert_eq!(
            login_item(),
            LoginItem::Unavailable(Unavailable::NotBundled)
        );
    }

    #[test]
    #[ignore = "Requires macOS icon services and Launch Services access; run explicitly outside restricted environments"]
    fn app_icons_are_drawn_off_the_main_thread() {
        // Test drawing, not Launch Services registration (unavailable in restricted runs).
        let terminal = PathBuf::from("/System/Applications/Utilities/Terminal.app");
        assert!(terminal.is_dir(), "Terminal ships with macOS");
        let icon = std::thread::spawn(move || platform::icon(&terminal))
            .join()
            .unwrap()
            .expect("Terminal's icon");
        assert_eq!(icon.dimensions(), (ICON_PIXELS, ICON_PIXELS));
        let opaque = icon.pixels().filter(|pixel| pixel[3] == 255).count();
        assert!(opaque > icon.len() / 4 / 4, "{opaque} opaque pixels");
        // Its corners are rounded away.
        assert_eq!(icon.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn open_menu_always_ends_with_default_and_terminal() {
        let apps = apps();
        let openers: Vec<_> = apps.iter().map(|app| app.opener).collect();
        assert!(openers.ends_with(&[Opener::DefaultApp, Opener::Terminal]));
        // Editor discovery and icons can be unavailable; the actions must remain usable.
    }

    #[test]
    fn never_registered_bundle_stays_toggleable() {
        use objc2_service_management::SMAppServiceStatus as Status;
        // Observed natively: a bundle never registered reports NotFound, and register succeeds.
        for (status, expected) in [
            (Status::NotFound, LoginItem::Disabled),
            (Status::NotRegistered, LoginItem::Disabled),
            (Status::Enabled, LoginItem::Enabled),
            (Status::RequiresApproval, LoginItem::RequiresApproval),
        ] {
            assert_eq!(platform::from_status(status), expected);
        }
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;

    #[test]
    fn snippets_are_named_by_content_with_the_language_extension() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("snippets");
        let first = snippet_in(&folder, "Rust", "fn main() {}").unwrap();
        assert_eq!(first.parent(), Some(folder.as_path()));
        assert_eq!(first.extension().unwrap(), "rs");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "fn main() {}\n");
        assert_eq!(snippet_in(&folder, "rust", "fn main() {}").unwrap(), first);
        let other = snippet_in(&folder, "../x", "fn other() {}").unwrap();
        assert_ne!(other, first);
        assert_eq!(other.extension().unwrap(), "txt");
        assert_eq!(other.parent(), Some(folder.as_path()));
    }

    #[cfg(unix)]
    #[test]
    fn only_images_and_documents_go_to_their_default_app() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("pic.png"), "png").unwrap();
        std::fs::write(at("notes.MD"), "# notes").unwrap();
        std::fs::write(at("run.command"), "#!/bin/sh\n").unwrap();
        std::fs::write(at("tool.py"), "print()\n").unwrap();
        std::fs::create_dir(at("folder.pdf")).unwrap();
        std::os::unix::fs::symlink(at("run.command"), at("shot.png")).unwrap();
        std::os::unix::fs::symlink(at("tool.py"), at("read.md")).unwrap();
        for name in ["pic.png", "notes.MD"] {
            let real = std::fs::canonicalize(at(name)).unwrap();
            assert_eq!(viewable(&at(name)), Ok(real));
        }
        for name in [
            "shot.png",
            "read.md",
            "run.command",
            "tool.py",
            "folder.pdf",
            "missing.png",
        ] {
            assert!(viewable(&at(name)).is_err(), "{name}");
        }
    }

    #[test]
    fn terminals_open_in_a_folder_never_at_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let folder = real.join("src");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("run.sh"), "#!/bin/sh\n").unwrap();
        assert_eq!(terminal_folder(&folder.join("run.sh")), Ok(folder.clone()));
        assert_eq!(terminal_folder(&folder), Ok(folder.clone()));
        assert!(terminal_folder(&folder.join("missing")).is_err());
        #[cfg(target_os = "macos")]
        {
            // An app is a folder Finder shows as a file: the terminal opens beside it.
            let app = real.join("Tool.app");
            std::fs::create_dir_all(app.join("Contents")).unwrap();
            assert_eq!(terminal_folder(&app), Ok(real.clone()));
            assert_eq!(
                terminal_folder(&app.join("Contents")),
                Ok(app.join("Contents"))
            );
        }
    }

    #[test]
    fn openers_round_trip_through_their_config_keys() {
        let all: Vec<_> = Editor::ALL
            .map(Opener::Editor)
            .into_iter()
            .chain([Opener::DefaultApp, Opener::Terminal, Opener::Reveal])
            .collect();
        for &opener in &all {
            assert_eq!(Opener::from_key(opener.key()), Some(opener));
        }
        let keys: std::collections::HashSet<_> = all.iter().map(|opener| opener.key()).collect();
        assert_eq!(keys.len(), all.len());
        assert_eq!(Opener::from_key("emacs"), None);
    }

    #[test]
    fn opening_a_file_names_where() {
        let path = || "/p/a.rs".to_owned();
        assert_eq!(
            FileOpen::new(Opener::Editor(Editor::Zed), path(), Some(3)),
            FileOpen::Editor {
                editor: Some(Editor::Zed),
                path: path(),
                line: Some(3)
            }
        );
        assert_eq!(
            FileOpen::new(Opener::Terminal, path(), Some(3)),
            FileOpen::Terminal(path())
        );
        assert_eq!(
            FileOpen::new(Opener::DefaultApp, path(), None),
            FileOpen::DefaultApp(path())
        );
        assert_eq!(
            FileOpen::new(Opener::Reveal, path(), None),
            FileOpen::Reveal(path())
        );
        // A relative path could read as a flag to the editor's command line.
        let relative = FileOpen::Editor {
            editor: Some(Editor::VsCode),
            path: "--install-extension=x".into(),
            line: None,
        };
        assert!(open_file(&relative).unwrap_err().contains("absolute"));
    }

    #[test]
    fn editors_that_take_a_line_have_a_tool_in_their_app() {
        let app = Path::new("/Apps/Editor.app");
        let tool = |editor| line_tool(editor, app);
        assert_eq!(
            tool(Editor::VsCode),
            Some((app.join("Contents/Resources/app/bin/code"), Goto::Flag))
        );
        assert_eq!(
            tool(Editor::Cursor),
            Some((app.join("Contents/Resources/app/bin/cursor"), Goto::Flag))
        );
        assert_eq!(
            tool(Editor::Zed),
            Some((app.join("Contents/MacOS/cli"), Goto::Suffix))
        );
        assert_eq!(
            tool(Editor::Xcode),
            Some((app.join("Contents/Developer/usr/bin/xed"), Goto::Line))
        );
        assert_eq!(tool(Editor::System), None);
    }

    #[test]
    fn the_first_installed_editor_wins() {
        let installed = [Editor::Zed, Editor::System];
        let found = first_editor(|editor| installed.contains(&editor).then_some(editor.name()));
        assert_eq!(found, Some((Editor::Zed, "Zed")));
        assert_eq!(first_editor(|_| None::<()>), None);
    }

    #[test]
    fn editors_are_told_the_line_their_way() {
        let path = Path::new("src/main.rs");
        let args = |goto, line| editor_args(goto, path, line);
        assert_eq!(args(Goto::Flag, Some(12)), ["--goto", "src/main.rs:12"]);
        assert_eq!(args(Goto::Suffix, Some(12)), ["src/main.rs:12"]);
        assert_eq!(args(Goto::Line, Some(12)), ["--line", "12", "src/main.rs"]);
        assert_eq!(
            args(Goto::NotepadPlusPlus, Some(12)),
            ["-n12", "src/main.rs"]
        );
        assert_eq!(args(Goto::NotepadPlusPlus, None), ["src/main.rs"]);
        assert_eq!(args(Goto::None, Some(12)), ["src/main.rs"]);
        for goto in [Goto::Flag, Goto::Suffix, Goto::Line, Goto::None] {
            assert_eq!(args(goto, None), ["src/main.rs"]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_open_menu_reads_a_native_icon_at_a_unicode_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("应用图标.ico");
        std::fs::write(&path, include_bytes!("../assets/meerkat-app-icon.ico")).unwrap();
        let icon = platform::icon(&path).expect("native Windows icon");
        assert_eq!(icon.dimensions(), (ICON_PIXELS, ICON_PIXELS));
        assert!(icon.pixels().any(|pixel| pixel[3] == 0));
        assert!(icon.pixels().any(|pixel| pixel[3] == 255));
        assert!(platform::icon(&dir.path().join("missing.exe")).is_none());
    }

    #[test]
    fn startup_entries_switched_off_have_an_odd_flag() {
        assert!(startup_switched_off(3));
        assert!(!startup_switched_off(2));
    }
}
