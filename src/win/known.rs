//! The user's Pictures folder, from the shell (it may be redirected to another drive or to OneDrive).

use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

/// Asks the shell; call it from a worker thread.
pub fn pictures() -> Option<PathBuf> {
    // SAFETY: the returned string is the shell's, freed with CoTaskMemFree after it is copied
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as *const _));
        path
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pictures_folder_is_found() {
        let p = super::pictures().expect("a Pictures folder");
        assert!(p.is_absolute(), "{p:?}");
    }
}
