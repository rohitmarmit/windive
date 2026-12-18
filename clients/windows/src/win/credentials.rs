//! Model keys in Windows Credential Manager, as the Mac app keeps them in the
//! login Keychain: one generic credential per key variable, named
//! `WinDive/<VARIABLE>` (for example `WinDive/OPENAI_API_KEY`), stored for
//! this user on this computer only (CRED_PERSIST_LOCAL_MACHINE: it does not
//! roam). A key is read only to start the brain, which gets it in its
//! environment; it is never written to a file or a log.

use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

/// The credential's name for a key variable.
pub fn target(variable: &str) -> String {
    format!("WinDive/{variable}")
}

/// Save (or replace) the key for `variable`.
pub fn save(variable: &str, key: &str) -> Result<(), String> {
    let name = HSTRING::from(target(variable));
    let user = HSTRING::from("WinDive");
    let mut blob: Vec<u8> = key.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr() as *mut u16),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_ptr() as *mut u16),
    };
    // SAFETY: every pointer in `cred` points into `name`, `user` and `blob`,
    // which outlive the call; CredWriteW copies what it keeps.
    let result = unsafe { CredWriteW(&cred, 0) };
    // Do not leave the key in this buffer longer than needed.
    blob.iter_mut().for_each(|b| *b = 0);
    result.map_err(|e| format!("cannot save the key in Credential Manager: {e}"))
}

/// The key saved for `variable`; None when there is none.
pub fn load(variable: &str) -> Option<String> {
    let name = HSTRING::from(target(variable));
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: a valid name and out pointer; the result is freed below.
    unsafe { CredReadW(&name, CRED_TYPE_GENERIC, None, &mut found) }.ok()?;
    if found.is_null() {
        return None;
    }
    // SAFETY: CredReadW returned a credential whose blob holds
    // CredentialBlobSize bytes; it is copied before CredFree.
    let key = unsafe {
        let c = &*found;
        let bytes = if c.CredentialBlob.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
        };
        let key = String::from_utf8(bytes.to_vec()).ok();
        CredFree(found as *const _);
        key
    };
    key.filter(|k| !k.trim().is_empty())
}

/// Remove the key for `variable`; Ok when there was none.
pub fn delete(variable: &str) -> Result<(), String> {
    let name = HSTRING::from(target(variable));
    // SAFETY: a valid name.
    match unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(format!("cannot remove the key from Credential Manager: {e}")),
    }
}
