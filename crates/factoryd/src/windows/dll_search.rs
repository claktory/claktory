//! Where Windows looks for the DLLs factoryd loads after it starts: only
//! System32 and factoryd's own folder, never the folder it was started in
//! or PATH, so a DLL someone left in a working directory (Downloads, an
//! agent's project) is never loaded into the backend that holds the
//! vault's key.

use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

/// First thing in main, before anything could load a DLL by name.
pub fn limit() -> std::io::Result<()> {
    // SAFETY: takes only flags; it changes this process's DLL search order.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
