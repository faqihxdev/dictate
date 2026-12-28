use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::OnceLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(default)]
pub struct Settings {
    pub sounds: bool,
    pub single_line_terminals: bool,
    pub smart_formatting: bool,
    pub launch_at_login: bool,
    /// A cpal device id; None follows the system default microphone.
    pub microphone: Option<String>,
    /// Its name, to show while it is unplugged.
    pub microphone_name: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sounds: true,
            single_line_terminals: true,
            smart_formatting: true,
            launch_at_login: true,
            microphone: None,
            microphone_name: None,
        }
    }
}

/// DICTATE_TEST_KEYS=1 marks a scripted run beside the installed copy. It leaves the real
/// keyboard, the focused window, the synced dictionary and the startup entry alone.
pub fn test_run() -> bool {
    static TEST_RUN: OnceLock<bool> = OnceLock::new();
    *TEST_RUN.get_or_init(|| std::env::var_os("DICTATE_TEST_KEYS").is_some_and(|v| v == "1"))
}

pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"));
    let dir = base.unwrap_or_else(std::env::temp_dir).join("Dictate");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn exists() -> bool {
    settings_path().exists()
}

pub fn load() -> Settings {
    fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(settings: &Settings) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    fs::write(settings_path(), json)
}

/// Secrets live in Windows Credential Manager. On macOS they are files only the
/// user can read: an unsigned app's Keychain items prompt again after every rebuild.
pub mod secret {
    pub const GEMINI_KEY: &str = "GeminiApiKey";
    pub const SYNC: &str = "DictionarySync";

    #[cfg(windows)]
    pub use self::windows::{read, write};

    #[cfg(windows)]
    mod windows {
        use windows::core::{HSTRING, PWSTR};
        use windows::Win32::Security::Credentials::{
            CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        };

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        pub fn read(name: &str) -> Option<String> {
            unsafe {
                let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
                CredReadW(&HSTRING::from(format!("Dictate/{name}")), CRED_TYPE_GENERIC, None, &mut cred).ok()?;
                let c = &*cred;
                let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                let value = String::from_utf8(blob.to_vec()).ok();
                CredFree(cred as *const _);
                value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
            }
        }

        pub fn write(name: &str, value: &str) -> std::io::Result<()> {
            let mut target = wide(&format!("Dictate/{name}"));
            let mut user = wide("dictate");
            let mut blob = value.trim().as_bytes().to_vec();
            let cred = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(target.as_mut_ptr()),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                UserName: PWSTR(user.as_mut_ptr()),
                ..Default::default()
            };
            unsafe { CredWriteW(&cred, 0) }.map_err(std::io::Error::other)
        }
    }

    #[cfg(target_os = "macos")]
    pub use self::macos::{read, write};

    #[cfg(target_os = "macos")]
    mod macos {
        use std::{
            fs::{self, DirBuilder, OpenOptions},
            io::Write,
            os::unix::fs::{DirBuilderExt, OpenOptionsExt},
            path::PathBuf,
        };

        fn dir() -> PathBuf {
            let dir = super::super::data_dir().join("secrets");
            let _ = DirBuilder::new().mode(0o700).recursive(true).create(&dir);
            dir
        }

        pub fn read(name: &str) -> Option<String> {
            let value = fs::read_to_string(dir().join(name)).ok()?;
            Some(value.trim().to_string()).filter(|v| !v.is_empty())
        }

        pub fn write(name: &str, value: &str) -> std::io::Result<()> {
            let path = dir().join(name);
            let tmp = path.with_extension("tmp");
            let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            file.write_all(value.trim().as_bytes())?;
            file.sync_all()?;
            fs::rename(tmp, path)
        }
    }
}
