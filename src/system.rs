//! What the setup changes in Windows: shortcuts, the registry, and what the user is told outside
//! of the program's own windows.

use std::path::{Path, PathBuf};

/// Shown when there is no window of our own to show it in.
pub fn message(title: &str, text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let (title, text) = (wide(title), wide(text));
        // SAFETY: both texts end with a zero and live until the box is closed.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            )
        };
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}

#[cfg(windows)]
fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.as_ref().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
pub use registry::*;

/// Keys and values of the present user.
#[cfg(windows)]
mod registry {
    use super::wide;
    use std::{io, ptr::null};
    use windows_sys::Win32::System::Registry::*;

    fn check(code: u32) -> io::Result<()> {
        match code {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }

    /// An empty name is the default value of the key.
    pub fn set_text(key: &str, name: &str, text: &str) -> io::Result<()> {
        let text = wide(text);
        let size = (text.len() * 2) as u32;
        let (key, name) = (wide(key), wide(name));
        // SAFETY: the texts end with a zero, and the size is that of the data.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                text.as_ptr().cast(),
                size,
            )
        })
    }

    pub fn set_number(key: &str, name: &str, number: u32) -> io::Result<()> {
        let (key, name) = (wide(key), wide(name));
        // SAFETY: as above, with a number of four bytes.
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_DWORD,
                (&raw const number).cast(),
                4,
            )
        })
    }

    pub fn text(key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key), wide(name));
        let mut text = vec![0_u16; 4096];
        let mut size = (text.len() * 2) as u32;
        // SAFETY: Windows writes at most `size` bytes and a zero at the end.
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let length = text.iter().position(|&unit| unit == 0)?;
        (code == 0).then(|| String::from_utf16_lossy(&text[..length]))
    }

    pub fn remove_value(key: &str, name: &str) {
        let (key, name) = (wide(key), wide(name));
        // SAFETY: the texts end with a zero.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    }

    /// The key with everything in it.
    pub fn remove_key(key: &str) {
        let key = wide(key);
        // SAFETY: the text ends with a zero.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    }

    /// Let Explorer show new icons and names of files.
    pub fn files_changed() {
        use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
        // SAFETY: this event has no data.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
    }
}

#[derive(Clone, Copy)]
pub enum Known {
    Desktop,
    /// The programs of the start menu.
    Programs,
}

/// Where Windows has this folder of the user, wherever it was moved to.
#[cfg(windows)]
pub fn known_folder(folder: Known) -> Option<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
    };
    let id = match folder {
        Known::Desktop => &FOLDERID_Desktop,
        Known::Programs => &FOLDERID_Programs,
    };
    // SAFETY: the text that Windows gives is copied and then freed.
    unsafe {
        let text = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0.cast()));
        path
    }
}

/// Make a shortcut to a program.
#[cfg(windows)]
pub fn shortcut(file: &Path, program: &Path) -> std::io::Result<()> {
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IPersistFile,
            },
            UI::Shell::{IShellLinkW, ShellLink},
        },
        core::{HSTRING, Interface},
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let make = || -> windows::core::Result<()> {
        // SAFETY: the objects are only used in here, between the start and the end of COM.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(program))?;
            if let Some(folder) = program.parent() {
                link.SetWorkingDirectory(&HSTRING::from(folder))?;
            }
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(file), true)
        }
    };
    // SAFETY: every start that worked has its end.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let made = make();
    if started {
        unsafe { CoUninitialize() };
    }
    made.map_err(std::io::Error::other)
}
