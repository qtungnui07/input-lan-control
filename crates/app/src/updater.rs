//! Self-update from GitHub Releases.
//!
//! Each release carries `ShareDesk-x.y.z-x64.msi` and
//! `ShareDesk-x.y.z-x64.msi.sha256`. The MSI is downloaded only after the user
//! agrees, verified against the checksum, then installed with
//! `msiexec /passive`; the MSI's MajorUpgrade replaces the running version and
//! ShareDesk is started again afterwards.

use anyhow::{anyhow, Context};
use sharedesk_core::update::{is_newer, parse_version, verify_download};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub msi_name: String,
    pub msi_url: String,
    pub sha_url: Option<String>,
}

const USER_AGENT: &str = concat!("ShareDesk-Updater/", env!("CARGO_PKG_VERSION"));

/// Parse the GitHub "latest release" JSON.
pub fn parse_release(json: &serde_json::Value) -> Option<Release> {
    let tag = json.get("tag_name")?.as_str()?;
    let version = parse_version(tag)?.to_string();
    let notes = json
        .get("body")
        .and_then(|b| b.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let assets = json.get("assets")?.as_array()?;
    let named = |pred: &dyn Fn(&str) -> bool| {
        assets.iter().find_map(|a| {
            let name = a.get("name")?.as_str()?;
            if !pred(name) {
                return None;
            }
            let url = a.get("browser_download_url")?.as_str()?;
            Some((name.to_string(), url.to_string()))
        })
    };
    let (msi_name, msi_url) = named(&|n: &str| n.ends_with("-x64.msi"))?;
    let sha_name = format!("{msi_name}.sha256");
    let sha_url = named(&|n: &str| n == sha_name).map(|(_, u)| u);
    Some(Release {
        version,
        notes,
        msi_name,
        msi_url,
        sha_url,
    })
}

/// Latest release if it is newer than this build.
pub fn check(repo: &str) -> anyhow::Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = ureq::get(&url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(15))
        .call();
    let json: serde_json::Value = match resp {
        Ok(r) => r.into_json()?,
        Err(ureq::Error::Status(404, _)) => return Ok(None), // no releases yet
        Err(e) => return Err(e.into()),
    };
    let rel = parse_release(&json).ok_or_else(|| anyhow!("release has no x64 MSI"))?;
    Ok(is_newer(env!("CARGO_PKG_VERSION"), &rel.version).then_some(rel))
}

/// Download and verify the installer into `dir`.
pub fn download(
    rel: &Release,
    dir: &Path,
    mut progress: impl FnMut(f32),
) -> anyhow::Result<PathBuf> {
    let sha_url = rel
        .sha_url
        .as_ref()
        .ok_or_else(|| anyhow!("release has no .sha256 checksum; refusing to install"))?;
    let sha_text = ureq::get(sha_url)
        .set("User-Agent", USER_AGENT)
        .call()?
        .into_string()?;

    std::fs::create_dir_all(dir)?;
    let path = dir.join(&rel.msi_name);
    let resp = ureq::get(&rel.msi_url)
        .set("User-Agent", USER_AGENT)
        .call()?;
    let total: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(&path).context("creating installer file")?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        if let Some(t) = total {
            progress((done as f64 / t as f64) as f32);
        }
    }
    file.flush()?;
    drop(file);
    if let Err(e) = verify_download(&path, &sha_text) {
        let _ = std::fs::remove_file(&path);
        return Err(anyhow!("{e}"));
    }
    Ok(path)
}

/// Run the installer once this process has exited, then start ShareDesk.
pub fn install_and_restart(msi: &Path) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let script = format!(
        "Start-Sleep -Seconds 2; \
         $p = Start-Process msiexec.exe -ArgumentList '/i','\"{msi}\"','/passive','/norestart' -Wait -PassThru; \
         Start-Process -FilePath '{exe}'",
        msi = msi.display(),
        exe = exe.display()
    );
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 | 0x0000_0008); // no window, detached
    }
    cmd.spawn().context("starting installer")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_release() {
        let json = serde_json::json!({
            "tag_name": "v0.2.0",
            "body": "- Faster file transfer\n",
            "assets": [
                {"name": "ShareDesk-0.2.0-x64.msi", "browser_download_url": "https://x/msi"},
                {"name": "ShareDesk-0.2.0-x64.msi.sha256", "browser_download_url": "https://x/sha"},
                {"name": "source.zip", "browser_download_url": "https://x/zip"}
            ]
        });
        let r = parse_release(&json).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.notes, "- Faster file transfer");
        assert_eq!(r.msi_url, "https://x/msi");
        assert_eq!(r.sha_url.as_deref(), Some("https://x/sha"));
    }

    #[test]
    fn release_without_msi_is_ignored() {
        let json = serde_json::json!({"tag_name": "v1.0.0", "assets": []});
        assert!(parse_release(&json).is_none());
    }

    #[test]
    fn missing_checksum_refuses_download() {
        let rel = Release {
            version: "9.9.9".into(),
            notes: String::new(),
            msi_name: "x.msi".into(),
            msi_url: "https://invalid.invalid/x.msi".into(),
            sha_url: None,
        };
        let d = tempfile::tempdir().unwrap();
        let err = download(&rel, d.path(), |_| {}).unwrap_err();
        assert!(err.to_string().contains("checksum"));
    }
}
