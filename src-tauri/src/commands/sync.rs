use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use russh::client;
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncWriteExt;

use crate::models::{AppError, ProgressEvent, Result};
use crate::state::AppState;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SyncAuth {
    Auto,
    Password {
        password: String,
    },
    KeyFile {
        path: String,
        passphrase: Option<String>,
    },
}

struct SshClientHandler;

/// Attempts per file before a stalled upload aborts the whole sync.
const MAX_UPLOAD_ATTEMPTS: u32 = 3;

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        Ok(true)
    }
}

#[tauri::command]
pub async fn sync_modpack_to_remote(
    app: AppHandle,
    state: State<'_, AppState>,
    auth: Option<SyncAuth>,
    verbose: Option<bool>,
) -> Result<()> {
    let verbose = verbose.unwrap_or(false);
    let config = state.get_config()?;

    let export_dir = config
        .last_export_dir
        .as_deref()
        .map(expand_tilde)
        .ok_or_else(|| {
            AppError::Validation(
                "No export directory recorded - export a modpack first.".to_string(),
            )
        })?;
    let export_dir = PathBuf::from(export_dir);

    if !export_dir.exists() {
        return Err(AppError::Validation(format!(
            "Export directory '{}' not found - export a modpack first.",
            export_dir.display()
        )));
    }

    let (remote_host, remote_path) = crate::commands::profiles::resolve_sync_details(&state)?;
    let remote_host = remote_host.as_deref().ok_or_else(|| {
        AppError::Validation("No remote host configured. Set it in Settings.".to_string())
    })?;
    let remote_path = remote_path
        .clone()
        .ok_or_else(|| AppError::Validation("No remote path configured.".to_string()))?;

    let (username, hostname) = parse_user_host(remote_host)?;

    let emit_progress = |msg: &str, percent: f32| {
        let _ = app.emit(
            "sync_progress",
            ProgressEvent {
                operation: "sync".to_string(),
                file: String::new(),
                percent,
                message: msg.to_string(),
                total_bytes: None,
                processed_bytes: None,
            },
        );
    };

    emit_progress("Connecting...", 0.0);

    let config_arc = Arc::new(client::Config {
        window_size: 16 * 1024 * 1024,
        maximum_packet_size: 64 * 1024,
        ..client::Config::default()
    });
    let mut session = client::connect(config_arc, (hostname.as_str(), 22u16), SshClientHandler)
        .await
        .map_err(|e| AppError::Validation(format!("SSH connect failed: {e}")))?;

    let authenticated = authenticate(&mut session, &username, auth).await?;
    if !authenticated {
        return Err(AppError::Validation("AUTH_REQUIRED".to_string()));
    }

    emit_progress("Opening SFTP session...", 2.0);

    let channel = session
        .channel_open_session()
        .await
        .map_err(|e| AppError::Validation(format!("Failed to open channel: {e}")))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| AppError::Validation(format!("Failed to start SFTP: {e}")))?;
    let sftp = SftpSession::new(channel.into_stream())
        .await
        .map_err(|e| AppError::Validation(format!("Failed to create SFTP session: {e}")))?;
    // russh-sftp defaults to a 10 s per-request timeout. Hosts that ack writes
    // slowly (FileZilla tolerates this; we did not) surface as plain "Timeout"
    // on large mod zips, so allow a full minute per request.
    sftp.set_timeout(60);

    emit_progress("Scanning remote...", 5.0);

    ensure_remote_dir(&sftp, &remote_path).await?;
    let mods_remote = format!("{remote_path}/mods");
    ensure_remote_dir(&sftp, &mods_remote).await?;

    let remote_files = list_remote_files(&sftp, &remote_path).await?;
    let local_files = list_local_files(&export_dir)?;

    let total = local_files.len();

    let mut sorted_files: Vec<(String, u64)> =
        local_files.iter().map(|(k, v)| (k.clone(), *v)).collect();
    sorted_files.sort_by(|(a, _), (b, _)| {
        let a_json = a == "modpack.json";
        let b_json = b == "modpack.json";
        match (a_json, b_json) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => {
                let a_name = a.strip_prefix("mods/").unwrap_or(a.as_str());
                let b_name = b.strip_prefix("mods/").unwrap_or(b.as_str());
                a_name.to_lowercase().cmp(&b_name.to_lowercase())
            }
        }
    });

    let total_mods = sorted_files
        .iter()
        .filter(|(p, _)| p.starts_with("mods/"))
        .count();
    let mut mod_num: usize = 0;
    let mut skipped: usize = 0;

    for (done, (rel_path, local_size)) in sorted_files.iter().enumerate() {
        let remote_size = remote_files.get(rel_path).copied();
        let needs_upload = remote_size != Some(*local_size);
        let pct = 10.0 + (done as f32 / total.max(1) as f32) * 80.0;
        let display = rel_path.strip_prefix("mods/").unwrap_or(rel_path.as_str());
        let is_mod = rel_path.starts_with("mods/");
        if is_mod {
            mod_num += 1;
        }
        let counter_str = if is_mod {
            format!(" [{mod_num} / {total_mods}]")
        } else {
            String::new()
        };

        if needs_upload {
            let local_full = export_dir.join(rel_path.as_str());
            let remote_full = format!("{remote_path}/{rel_path}");

            let upload_start = std::time::Instant::now();
            // Transient "Timeout" acks happen on slow hosts; retry the whole
            // file so one stall does not abort a 57-file sync.
            let mut attempt: u32 = 0;
            loop {
                attempt += 1;
                match upload_one_file(
                    &app,
                    &sftp,
                    &local_full,
                    &remote_full,
                    rel_path,
                    *local_size,
                    pct,
                    &counter_str,
                    display,
                    upload_start,
                )
                .await
                {
                    Ok(()) => break,
                    Err(e) if attempt < MAX_UPLOAD_ATTEMPTS => {
                        let _ = app.emit(
                            "sync_progress",
                            ProgressEvent {
                                operation: "sync_uploading".to_string(),
                                file: rel_path.clone(),
                                percent: pct,
                                message: format!(
                                    "Retrying{counter_str} {display} (attempt {attempt}/{MAX_UPLOAD_ATTEMPTS}): {e}"
                                ),
                                total_bytes: Some(*local_size),
                                processed_bytes: None,
                            },
                        );
                        // `create` truncates, so the next attempt starts clean.
                        tokio::time::sleep(std::time::Duration::from_secs(attempt as u64)).await;
                    }
                    Err(e) => return Err(e),
                }
            }

            let elapsed = upload_start.elapsed().as_secs_f64();
            let speed_str = if elapsed > 0.001 {
                format!(
                    " ({:.1} MiB/s)",
                    (*local_size as f64 / 1_048_576.0) / elapsed
                )
            } else {
                String::new()
            };
            let _ = app.emit(
                "sync_progress",
                ProgressEvent {
                    operation: "sync_upload".to_string(),
                    file: rel_path.clone(),
                    percent: pct,
                    message: format!("Uploaded{counter_str} {display}{speed_str}"),
                    total_bytes: Some(*local_size),
                    processed_bytes: Some(*local_size),
                },
            );
        } else if verbose {
            let _ = app.emit(
                "sync_progress",
                ProgressEvent {
                    operation: "sync_skip".to_string(),
                    file: rel_path.clone(),
                    percent: pct,
                    message: format!("  {display} - skipped"),
                    total_bytes: None,
                    processed_bytes: None,
                },
            );
        } else {
            skipped += 1;
        }
    }

    if !verbose && skipped > 0 {
        emit_progress(&format!("Modpack in sync - {skipped} files matched"), 90.0);
    }

    for rel_path in remote_files.keys() {
        if !local_files.contains_key(rel_path) {
            let remote_full = format!("{remote_path}/{rel_path}");
            let display = rel_path.strip_prefix("mods/").unwrap_or(rel_path.as_str());
            let _ = app.emit(
                "sync_progress",
                ProgressEvent {
                    operation: "sync_delete".to_string(),
                    file: rel_path.clone(),
                    percent: 90.0,
                    message: format!("✕ {display} - deleted from remote"),
                    total_bytes: None,
                    processed_bytes: None,
                },
            );
            let _ = sftp.remove_file(&remote_full).await;
        }
    }

    let _ = sftp.close().await;

    let _ = app.emit(
        "sync_progress",
        ProgressEvent {
            operation: "complete".to_string(),
            file: String::new(),
            percent: 100.0,
            message: "Sync complete!".to_string(),
            total_bytes: None,
            processed_bytes: None,
        },
    );

    Ok(())
}

#[tauri::command]
pub async fn test_sync_auth(state: State<'_, AppState>, auth: SyncAuth) -> Result<()> {
    let config = state.get_config()?;
    let remote_host = config
        .sync_remote_host
        .as_deref()
        .ok_or_else(|| AppError::Validation("No remote host configured.".into()))?;
    let (username, hostname) = parse_user_host(remote_host)?;
    let cfg = Arc::new(client::Config {
        window_size: 16 * 1024 * 1024,
        maximum_packet_size: 64 * 1024,
        ..client::Config::default()
    });
    let mut session = client::connect(cfg, (hostname.as_str(), 22u16), SshClientHandler)
        .await
        .map_err(|e| AppError::Validation(format!("SSH connect failed: {e}")))?;
    let ok = authenticate(&mut session, &username, Some(auth)).await?;
    if !ok {
        return Err(AppError::Validation("Authentication failed".into()));
    }
    Ok(())
}

/// Copies one local file to the remote path, waiting for the server to
/// confirm every write and the close. `File::drop` only sends CLOSE
/// fire-and-forget, so without the explicit `shutdown` below pending write
/// acks are never awaited and the *next* file fails with a bare "Timeout".
#[allow(clippy::too_many_arguments)]
async fn upload_one_file(
    app: &AppHandle,
    sftp: &SftpSession,
    local_full: &Path,
    remote_full: &str,
    rel_path: &str,
    local_size: u64,
    pct: f32,
    counter_str: &str,
    display: &str,
    upload_start: std::time::Instant,
) -> Result<()> {
    use tokio::io::AsyncReadExt;

    let mut local_file = tokio::fs::File::open(local_full)
        .await
        .map_err(|e| AppError::Validation(format!("Failed to open {local_full:?}: {e}")))?;

    let mut remote_file = sftp.create(remote_full).await.map_err(|e| {
        AppError::Validation(format!("Failed to create remote file {remote_full}: {e}"))
    })?;

    let mut bytes_written: u64 = 0;
    let mut buf = vec![0u8; 256 * 1024];

    loop {
        let n = local_file
            .read(&mut buf)
            .await
            .map_err(|e| AppError::Validation(format!("Failed to read {local_full:?}: {e}")))?;
        if n == 0 {
            break;
        }
        remote_file
            .write_all(&buf[..n])
            .await
            .map_err(|e| AppError::Validation(format!("Failed to write {remote_full}: {e}")))?;
        bytes_written += n as u64;

        let elapsed = upload_start.elapsed().as_secs_f64();
        let speed_str = if elapsed > 0.001 {
            format!(
                " - {:.1} MiB/s",
                (bytes_written as f64 / 1_048_576.0) / elapsed
            )
        } else {
            String::new()
        };
        let _ = app.emit(
            "sync_progress",
            ProgressEvent {
                operation: "sync_uploading".to_string(),
                file: rel_path.to_string(),
                percent: pct,
                message: format!("Uploading{counter_str} {display}{speed_str}"),
                total_bytes: Some(local_size),
                processed_bytes: Some(bytes_written),
            },
        );
    }

    // Drain pending write acks and wait for CLOSE - this is what surfaces a
    // stalled server as an error on *this* file instead of the next one.
    remote_file.shutdown().await.map_err(|e| {
        AppError::Validation(format!("Failed to finish upload of {remote_full}: {e}"))
    })?;

    Ok(())
}

async fn authenticate(
    session: &mut client::Handle<SshClientHandler>,
    username: &str,
    auth: Option<SyncAuth>,
) -> Result<bool> {
    match auth.unwrap_or(SyncAuth::Auto) {
        SyncAuth::Auto => {
            let home = dirs::home_dir().unwrap_or_default();
            let key_names = ["id_ed25519", "id_rsa", "id_ecdsa", "id_dsa"];
            for name in key_names {
                let path = home.join(".ssh").join(name);
                if !path.exists() {
                    continue;
                }
                if let Ok(key) = russh::keys::load_secret_key(&path, None) {
                    let key_with_alg = russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None);
                    if let Ok(result) = session.authenticate_publickey(username, key_with_alg).await
                    {
                        if result.success() {
                            return Ok(true);
                        }
                    }
                }
            }
            Ok(false)
        }
        SyncAuth::Password { password } => session
            .authenticate_password(username, password)
            .await
            .map(|r| r.success())
            .map_err(|e| AppError::Validation(format!("Password auth failed: {e}"))),
        SyncAuth::KeyFile { path, passphrase } => {
            let key = russh::keys::load_secret_key(path, passphrase.as_deref())
                .map_err(|e| AppError::Validation(format!("Failed to load key file: {e}")))?;
            let key_with_alg = russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), None);
            session
                .authenticate_publickey(username, key_with_alg)
                .await
                .map(|r| r.success())
                .map_err(|e| AppError::Validation(format!("Key file auth failed: {e}")))
        }
    }
}

async fn ensure_remote_dir(sftp: &SftpSession, path: &str) -> Result<()> {
    let _ = sftp.create_dir(path).await;
    Ok(())
}

async fn list_remote_files(sftp: &SftpSession, base: &str) -> Result<HashMap<String, u64>> {
    let mut map = HashMap::new();

    let entries = sftp
        .read_dir(base)
        .await
        .map_err(|e| AppError::Validation(format!("Failed to list remote dir: {e}")))?;

    for entry in entries {
        let name = entry.file_name();
        if entry.metadata().is_dir() {
            let sub = format!("{base}/{name}");
            if let Ok(sub_entries) = sftp.read_dir(&sub).await {
                for sub_entry in sub_entries {
                    let sub_name = sub_entry.file_name();
                    let size = sub_entry.metadata().size.unwrap_or(0);
                    map.insert(format!("{name}/{sub_name}"), size);
                }
            }
        } else {
            let size = entry.metadata().size.unwrap_or(0);
            map.insert(name, size);
        }
    }

    Ok(map)
}

fn list_local_files(base: &Path) -> Result<HashMap<String, u64>> {
    let mut map = HashMap::new();

    let top = std::fs::read_dir(base).map_err(|e| {
        AppError::Validation(format!("Cannot read export dir '{}': {e}", base.display()))
    })?;

    for entry in top.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry
            .metadata()
            .map_err(|e| AppError::Validation(format!("Cannot stat {name}: {e}")))?;

        if meta.is_dir() {
            let sub_dir = base.join(&name);
            if let Ok(sub) = std::fs::read_dir(&sub_dir) {
                for sub_entry in sub.flatten() {
                    let sub_name = sub_entry.file_name().to_string_lossy().into_owned();
                    let sub_meta = sub_entry.metadata().unwrap_or(meta.clone());
                    if !sub_meta.is_dir() {
                        map.insert(format!("{name}/{sub_name}"), sub_meta.len());
                    }
                }
            }
        } else {
            map.insert(name, meta.len());
        }
    }

    Ok(map)
}

fn parse_user_host(user_host: &str) -> Result<(String, String)> {
    let mut parts = user_host.splitn(2, '@');
    let user = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("Remote host must be in user@host format".to_string()))?
        .to_string();
    let host = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("Remote host must be in user@host format".to_string()))?
        .to_string();
    Ok((user, host))
}

fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().into_owned();
        }
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_user_host_splits_on_first_at() {
        assert_eq!(
            parse_user_host("deploy@example.com").unwrap(),
            ("deploy".to_string(), "example.com".to_string())
        );
        assert_eq!(
            parse_user_host("a@b@c").unwrap(),
            ("a".to_string(), "b@c".to_string())
        );
    }

    #[test]
    fn parse_user_host_rejects_missing_parts() {
        assert!(parse_user_host("example.com").is_err());
        assert!(parse_user_host("@example.com").is_err());
        assert!(parse_user_host("deploy@").is_err());
        assert!(parse_user_host("").is_err());
    }

    #[test]
    fn expand_tilde_leaves_plain_paths_alone() {
        assert_eq!(expand_tilde("/abs/path"), "/abs/path");
        assert_eq!(expand_tilde("relative"), "relative");
        // "~user/..." is not the current user's home, so it passes through.
        assert_eq!(expand_tilde("~other/x"), "~other/x");
    }

    #[test]
    fn expand_tilde_expands_home_prefix() {
        match dirs::home_dir() {
            Some(home) => {
                let expanded = expand_tilde("~/mods");
                assert_eq!(expanded, home.join("mods").to_string_lossy().into_owned());
            }
            None => {
                assert_eq!(expand_tilde("~/mods"), "~/mods");
            }
        }
    }
}
