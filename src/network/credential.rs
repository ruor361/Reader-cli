//! Only Reader's own generic credential for the exact OPDS endpoint and account.
use anyhow::{ensure, Context, Result};
use reqwest::Url;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn target(base: &Url, user: &str) -> Vec<u16> {
    // Windows target names are case insensitive. Preserve username and path case.
    let id = Sha256::digest(format!("{}\0{user}", base.as_str()));
    wide(&format!("ReaderCLI/CWA/{id:x}"))
}

pub(super) fn read(base: &Url, user: &str) -> Result<Option<String>> {
    let name = target(base, user);
    let mut raw = std::ptr::null_mut();
    // SAFETY: the name is NUL terminated and the output pointer is writable.
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(err).context("Cannot access Windows Credential Manager");
    }
    // SAFETY: a successful CredReadW returns one block owned by the caller.
    // Copy before freeing. CredentialBlob is byte-aligned, not necessarily u16-aligned.
    let decoded = unsafe {
        let c = &*raw;
        let size = c.CredentialBlobSize as usize;
        let value = if size == 0 || !size.is_multiple_of(2) || c.CredentialBlob.is_null() {
            None
        } else {
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, size);
            char::decode_utf16(
                bytes
                    .chunks_exact(2)
                    .map(|w| u16::from_le_bytes([w[0], w[1]])),
            )
            .collect::<std::result::Result<String, _>>()
            .ok()
        };
        CredFree(raw.cast());
        value
    };
    decoded
        .context("Saved Reader credential is invalid. Run reader network login.")
        .map(Some)
}

pub(super) fn write(base: &Url, user: &str, password: &str) -> Result<()> {
    ensure!(
        !user.contains('\0') && !user.is_empty() && !password.is_empty(),
        "Empty or invalid account"
    );
    let mut name = target(base, user);
    let mut username = wide(user);
    let mut blob: Vec<u16> = password.encode_utf16().collect();
    let size = blob.len() * 2;
    ensure!(
        size <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
        "Password exceeds Windows credential size limit"
    );
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        UserName: username.as_mut_ptr(),
        CredentialBlob: blob.as_mut_ptr().cast(),
        CredentialBlobSize: size as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: all three backing buffers remain live through the synchronous call.
    let result = unsafe { CredWriteW(&credential, 0) };
    blob.fill(0);
    if result == 0 {
        return Err(std::io::Error::last_os_error()).context("Cannot save Windows credential");
    }
    Ok(())
}

pub(super) fn forget(base: &Url, user: &str) -> Result<()> {
    let name = target(base, user);
    // SAFETY: name is NUL terminated and targets just this Reader login.
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(err).context("Cannot remove Windows credential");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_windows_credential_roundtrip() -> Result<()> {
        let base = Url::parse(&format!(
            "https://{}.invalid/shelf/opds",
            uuid::Uuid::new_v4()
        ))?;
        let user = "test";
        let password = format!("读📚{}", uuid::Uuid::new_v4());
        assert!(read(&base, user)?.is_none());
        write(&base, user, &password)?;
        let saved = read(&base, user);
        let other = read(&base, "Test");
        let sibling = read(&base.join("/other/opds")?, user);
        forget(&base, user)?;
        assert!(saved?.as_deref() == Some(password.as_str()));
        assert!(other?.is_none() && sibling?.is_none());
        assert!(read(&base, user)?.is_none());
        Ok(())
    }
}
