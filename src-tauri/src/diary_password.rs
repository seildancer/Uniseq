use std::fs::{self, File};
use std::io::Write;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::{AppState, CommandResult, ErrorDto, app_storage_dir};

const LEGACY_PASSWORD_FILE: &str = "diary-password.json";
const PIN_FILE: &str = "diary-pin.json";
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

#[derive(Serialize, Deserialize)]
struct PasswordHash {
    salt: [u8; 16],
    hash: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reset_at: Option<u64>,
}

fn read_hash(path: &Path) -> CommandResult<Option<PasswordHash>> {
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|_| {
            ErrorDto::app_config_unavailable("Could not read the saved diary password.")
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ErrorDto::io(&path, &error)),
    }
}

fn save_hash(path: &Path, password: &str) -> CommandResult<bool> {
    write_hash(path, password, None)
}

fn write_hash(path: &Path, password: &str, reset_at: Option<u64>) -> CommandResult<bool> {
    let mut stored = PasswordHash {
        salt: [0; 16],
        hash: [0; 32],
        reset_at,
    };
    SystemRandom::new().fill(&mut stored.salt).map_err(|_| {
        ErrorDto::app_config_unavailable("Could not generate a diary password salt.")
    })?;
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        &stored.salt,
        password.as_bytes(),
        &mut stored.hash,
    );

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| ErrorDto::io(dir, &error))?;
    }
    let temporary = path.with_extension(format!("{:032x}.tmp", u128::from_be_bytes(stored.salt)));
    let bytes = serde_json::to_vec(&stored)
        .map_err(|_| ErrorDto::app_config_unavailable("Could not encode the diary password."))?;
    let mut file =
        File::create_new(&temporary).map_err(|error| ErrorDto::io(&temporary, &error))?;
    let result = (|| {
        file.write_all(&bytes)
            .map_err(|error| ErrorDto::io(&temporary, &error))?;
        file.sync_all()
            .map_err(|error| ErrorDto::io(&temporary, &error))?;
        drop(file);
        if reset_at.is_some() {
            // Publish the replacement atomically. A failed reset leaves the previous hash in place.
            return fs::rename(&temporary, path)
                .map(|()| true)
                .map_err(|error| ErrorDto::io(path, &error));
        }
        // Publish the complete hash without replacing a password saved by another instance.
        match fs::hard_link(&temporary, &path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(ErrorDto::io(&path, &error)),
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn matches_hash(stored: &PasswordHash, password: &str) -> bool {
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        ITERATIONS,
        &stored.salt,
        password.as_bytes(),
        &stored.hash,
    )
    .is_ok()
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiaryConfirmation {
    Unlocked,
    ChoosePin,
    Incorrect,
}

fn is_pin(value: &str) -> bool {
    value.len() == 4 && value.bytes().all(|digit| digit.is_ascii_digit())
}

fn confirm(
    dir: &Path,
    pin: &str,
    confirmation: Option<&str>,
    previous_password: Option<&str>,
) -> CommandResult<DiaryConfirmation> {
    use DiaryConfirmation::{ChoosePin, Incorrect, Unlocked};

    let pin_path = dir.join(PIN_FILE);
    if let Some(stored) = read_hash(&pin_path)? {
        return Ok(if is_pin(pin) && matches_hash(&stored, pin) {
            Unlocked
        } else {
            Incorrect
        });
    }

    let legacy_path = dir.join(LEGACY_PASSWORD_FILE);
    let legacy_hash = read_hash(&legacy_path)?;
    if let Some(stored) = &legacy_hash {
        if !matches_hash(stored, previous_password.unwrap_or(pin)) {
            return Ok(Incorrect);
        }
        if !is_pin(pin) {
            return Ok(if previous_password.is_none() {
                ChoosePin
            } else {
                Incorrect
            });
        }
    } else if !is_pin(pin) || confirmation != Some(pin) {
        return Ok(Incorrect);
    }
    if save_hash(&pin_path, pin)? {
        if legacy_hash.is_some() {
            // The PIN takes precedence if the app closes before the old hash is removed.
            let _ = fs::remove_file(&legacy_path);
        }
        return Ok(Unlocked);
    }
    Ok(
        if read_hash(&pin_path)?.is_some_and(|stored| matches_hash(&stored, pin)) {
            Unlocked
        } else {
            Incorrect
        },
    )
}

#[tauri::command]
pub(crate) fn diary_password_mode(app: AppHandle) -> CommandResult<&'static str> {
    let dir = app_storage_dir(&app)?;
    if read_hash(&dir.join(PIN_FILE))?.is_some() {
        return Ok("pin");
    }
    if read_hash(&dir.join(LEGACY_PASSWORD_FILE))?.is_some() {
        return Ok("legacy");
    }
    Ok("setup")
}

#[tauri::command]
pub(crate) fn diary_pin_last_reset(app: AppHandle) -> CommandResult<Option<u64>> {
    Ok(read_hash(&app_storage_dir(&app)?.join(PIN_FILE))?.and_then(|stored| stored.reset_at))
}

fn reset_pin(dir: &Path, pin: &str, confirmation: &str) -> CommandResult<bool> {
    if !is_pin(pin) || confirmation != pin {
        return Ok(false);
    }
    let reset_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| {
            ErrorDto::app_config_unavailable("Could not determine the diary PIN reset time.")
        })?
        .as_secs();
    write_hash(&dir.join(PIN_FILE), pin, Some(reset_at))?;
    let _ = fs::remove_file(dir.join(LEGACY_PASSWORD_FILE));
    Ok(true)
}

#[tauri::command]
pub(crate) async fn reset_diary_pin(
    app: AppHandle,
    state: State<'_, AppState>,
    password: String,
    confirmation: String,
) -> CommandResult<bool> {
    let dir = app_storage_dir(&app)?;
    let lock = Arc::clone(&state.diary_password_lock);
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock.lock().map_err(|_| {
            ErrorDto::app_config_unavailable("Could not access the diary password.")
        })?;
        reset_pin(&dir, &password, &confirmation)
    })
    .await
    .map_err(|_| ErrorDto::app_config_unavailable("Could not reset the diary PIN."))?
}

#[tauri::command]
pub(crate) async fn confirm_diary_password(
    app: AppHandle,
    state: State<'_, AppState>,
    password: String,
    confirmation: Option<String>,
    previous_password: Option<String>,
) -> CommandResult<DiaryConfirmation> {
    let dir = app_storage_dir(&app)?;
    let lock = Arc::clone(&state.diary_password_lock);
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock.lock().map_err(|_| {
            ErrorDto::app_config_unavailable("Could not access the diary password.")
        })?;
        confirm(
            &dir,
            &password,
            confirmation.as_deref(),
            previous_password.as_deref(),
        )
    })
    .await
    .map_err(|_| ErrorDto::app_config_unavailable("Could not verify the diary password."))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use DiaryConfirmation::{ChoosePin, Incorrect, Unlocked};

    #[test]
    fn pin_reset_replaces_the_previous_pin_and_records_the_reset_time() {
        let dir = crate::unique_temp_dir("uniseq-diary-pin-reset");
        let path = dir.join(PIN_FILE);
        assert!(save_hash(&path, "0123").unwrap());
        assert!(!reset_pin(&dir, "6789", "6780").unwrap());
        let original = read_hash(&path).unwrap().unwrap();
        assert!(matches_hash(&original, "0123"));
        assert_eq!(original.reset_at, None);
        assert!(reset_pin(&dir, "6789", "6789").unwrap());
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Incorrect);
        assert_eq!(confirm(&dir, "6789", None, None).unwrap(), Unlocked);
        assert!(read_hash(&path).unwrap().unwrap().reset_at.is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_pin_requires_four_ascii_digits_and_matching_confirmation() {
        let dir = crate::unique_temp_dir("uniseq-diary-pin");
        let pin_path = dir.join(PIN_FILE);
        assert_eq!(
            confirm(&dir, "12345", Some("12345"), None).unwrap(),
            Incorrect
        );
        assert_eq!(
            confirm(&dir, "1a34", Some("1a34"), None).unwrap(),
            Incorrect
        );
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Incorrect);
        assert_eq!(
            confirm(&dir, "0123", Some("1234"), None).unwrap(),
            Incorrect
        );
        assert!(read_hash(&pin_path).unwrap().is_none());
        assert_eq!(confirm(&dir, "0123", Some("0123"), None).unwrap(), Unlocked);
        assert!(!save_hash(&pin_path, "4321").unwrap());
        assert_eq!(
            confirm(&dir, "4321", Some("4321"), None).unwrap(),
            Incorrect
        );
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Unlocked);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migration_requires_the_existing_password() {
        let dir = crate::unique_temp_dir("uniseq-diary-pin-migration");
        let legacy_path = dir.join(LEGACY_PASSWORD_FILE);
        assert!(save_hash(&legacy_path, "old password").unwrap());
        assert_eq!(
            confirm(&dir, "0123", None, Some("incorrect")).unwrap(),
            Incorrect
        );
        assert_eq!(
            confirm(&dir, "old password", None, None).unwrap(),
            ChoosePin
        );
        assert!(read_hash(&dir.join(PIN_FILE)).unwrap().is_none());
        assert_eq!(
            confirm(&dir, "0123", None, Some("old password")).unwrap(),
            Unlocked
        );
        assert!(read_hash(&legacy_path).unwrap().is_none());
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Unlocked);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn existing_four_digit_password_unlocks_on_first_entry() {
        let dir = crate::unique_temp_dir("uniseq-diary-existing-pin");
        let legacy_path = dir.join(LEGACY_PASSWORD_FILE);
        assert!(save_hash(&legacy_path, "0123").unwrap());
        assert_eq!(confirm(&dir, "0124", None, None).unwrap(), Incorrect);
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Unlocked);
        assert!(read_hash(&legacy_path).unwrap().is_none());
        assert_eq!(confirm(&dir, "0123", None, None).unwrap(), Unlocked);
        fs::remove_dir_all(dir).unwrap();
    }
}
