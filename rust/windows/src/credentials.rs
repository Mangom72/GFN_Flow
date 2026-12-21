//! Windows Credential Manager, with the same target names as the Python app
//! ("MacroStudioNative/<key>", older "MacroStudioWindows/<id>"). A run with its own data folder
//! (a dev or test run) keeps its own entries under "MacroStudioNative.<tag>/<key>".

use gfn_core::library::Secrets;
use gfn_core::{Error, Result};
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};

use crate::wide;

fn valid_key(key: &str) -> bool {
    (1..=150).contains(&key.len()) && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn target_name(key: &str) -> Result<String> {
    if !valid_key(key) {
        return Err(Error::msg("Invalid credential reference."));
    }
    Ok(match crate::paths::separate_tag() {
        Some(tag) => format!("MacroStudioNative.{tag}/{key}"),
        None => format!("MacroStudioNative/{key}"),
    })
}

/// The secret (or the user name, for account entries) at `target`; Ok(None) when missing.
fn read(target: &str, account: bool) -> Result<Option<String>> {
    let name = wide(target);
    let mut pointer: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut pointer) == 0 {
            if GetLastError() == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(Error::msg("Save the game credentials in the editor first."));
        }
        let entry = &*pointer;
        let value = if account {
            if entry.UserName.is_null() {
                String::new()
            } else {
                let mut length = 0;
                while *entry.UserName.add(length) != 0 {
                    length += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(entry.UserName, length))
            }
        } else {
            let bytes = std::slice::from_raw_parts(entry.CredentialBlob, entry.CredentialBlobSize as usize);
            let units: Vec<u16> = bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
            String::from_utf16_lossy(&units)
        };
        CredFree(pointer as _);
        Ok(Some(value))
    }
}

pub struct CredentialStore;

impl Secrets for CredentialStore {
    fn get(&self, key: &str) -> Result<String> {
        if let Some(value) = read(&target_name(key)?, false)? {
            return Ok(value);
        }
        let legacy: &[(&str, bool)] =
            if crate::paths::separate_tag().is_some() { &[] } else { &[("old-account.", true), ("old-password.", false)] };
        for &(prefix, account) in legacy {
            if let Some(identity) = key.strip_prefix(prefix) {
                if (1..=100).contains(&identity.len())
                    && identity.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                {
                    if let Some(value) = read(&format!("MacroStudioWindows/{identity}"), account)? {
                        return Ok(value);
                    }
                }
            }
        }
        Err(Error::msg("Save the game credentials in the editor first."))
    }

    fn store(&self, key: &str, value: &str) -> Result<()> {
        let target = wide(&target_name(key)?);
        let user = wide("Macro Studio");
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if blob.len() > 2560 {
            return Err(Error::msg("Windows credential exceeds the maximum size."));
        }
        let mut credential: CREDENTIALW = unsafe { std::mem::zeroed() };
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = target.as_ptr() as *mut u16;
        credential.CredentialBlobSize = blob.len() as u32;
        credential.CredentialBlob = blob.as_mut_ptr();
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
        credential.UserName = user.as_ptr() as *mut u16;
        let ok = unsafe { CredWriteW(&credential, 0) } != 0;
        blob.iter_mut().for_each(|b| *b = 0);
        if ok { Ok(()) } else { Err(Error::msg("Could not write to Windows Credential Manager.")) }
    }

    fn delete(&self, key: &str) -> Result<()> {
        let target = wide(&target_name(key)?);
        unsafe {
            if CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) == 0 && GetLastError() != ERROR_NOT_FOUND {
                return Err(Error::msg("Could not remove the credential from Windows Credential Manager."));
            }
        }
        Ok(())
    }
}

/// The account name stored with a legacy profile's password, if any.
pub fn legacy_account(credential_key: &str) -> Option<String> {
    let key = credential_key.strip_prefix("old-password.")?;
    CredentialStore.get(&format!("old-account.{key}")).ok()
}
