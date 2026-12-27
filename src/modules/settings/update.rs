//! Download only the exact setup asset from the project's GitHub release.
//! A matching digest permits local staging. Automatic installation additionally
//! requires a trusted signature from the running binary's signer.
use crate::sys::http;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

const REPO: &str = "ritheshh-cmyk/DynamicNotch";
const LIMIT: usize = 32 * 1024 * 1024;
const ARCH: &str = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
pub type Download = Result<Package, &'static str>;

pub fn version(v: &str) -> Option<[u32; 3]> {
    let mut parts = v.strip_prefix('v').unwrap_or(v).split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

#[derive(Clone)]
pub struct Release {
    pub tag: String,
    digest: Option<String>,
}
impl Release {
    fn parse(body: &[u8]) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_slice(body).ok()?;
        let tag = json["tag_name"].as_str()?;
        version(tag)?;
        if json["draft"] == true || json["prerelease"] == true {
            return None;
        }
        let name = format!("DynamicNotch-Setup-{ARCH}.exe");
        let digest = json["assets"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["name"] == name))
            .and_then(|item| item["digest"].as_str())
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(String::from);
        Some(Self { tag: tag.into(), digest })
    }
    pub fn latest() -> Option<Self> {
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let (status, body) = fetch(&url, 256 * 1024).ok()?;
        if status != 200 {
            return None;
        }
        Self::parse(&body)
    }
    pub fn downloadable(&self) -> bool {
        self.digest.is_some() && version(&self.tag) > version(env!("CARGO_PKG_VERSION"))
    }
    pub fn download(&self) -> Download {
        let digest = self
            .digest
            .as_ref()
            .filter(|_| self.downloadable())
            .ok_or("No verified installer for this architecture.")?;
        let name = format!("DynamicNotch-Setup-{ARCH}.exe");
        let dir = local()?.join("DynamicNotch").join("Updates");
        fs::create_dir_all(&dir).map_err(|_| "Cannot create the updates folder.")?;
        // Reuse a completed download on subsequent checks, verifying it again
        // under a read lock. Never overwrite an existing file on a failed check.
        let path = dir.join(format!("{}-{}-{name}", self.tag, &digest[..16]));
        let version = self.tag.trim_start_matches('v');
        if path.exists() {
            return Package::verify(&path, digest, version)
                .map_err(|_| "Cached installer failed verification. Remove it in the Updates folder.");
        }
        let url = format!("https://github.com/{REPO}/releases/download/{}/{name}", self.tag);
        let (status, body) = fetch(&url, LIMIT + 1).map_err(|_| "Download failed. Try again later.")?;
        if status != 200 || body.len() > LIMIT || !body.starts_with(b"MZ") {
            return Err("Unexpected installer response.");
        }
        let mut file = File::create_new(&path).map_err(|_| "Cannot create installer file.")?;
        let written = file.write_all(&body);
        drop(file);
        let result =
            written.map_err(|_| "Cannot save installer.").and_then(|_| Package::verify(&path, digest, version));
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }
}

fn local() -> Result<PathBuf, &'static str> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).ok_or("Local storage unavailable.")
}

fn fetch(url: &str, limit: usize) -> Result<(u16, Vec<u8>), String> {
    http::fetch(
        "GET",
        url,
        &[("User-Agent", format!("DynamicNotch/{}", env!("CARGO_PKG_VERSION")))],
        &[],
        http::Timeouts(3000, 5000, 5000, 10000),
        limit,
        &AtomicBool::new(false),
    )
}

pub struct Package {
    pub path: PathBuf,
    // Prevent writes, deletion or replacement between verification and launch.
    _guard: File,
    pub trusted: bool,
}
impl Package {
    fn verify(path: &Path, digest: &str, version: &str) -> Download {
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(path)
            .map_err(|_| "Cannot read the downloaded installer.")?;
        let current = std::env::current_exe().map_err(|_| "Cannot identify this installation.")?;
        let installed = local()?.join(r"Programs\DynamicNotch\dynamic-notch.exe");
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows unavailable.")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        // Fixed script. Release data and filesystem paths never become shell code.
        let result = Command::new(powershell)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", include_str!("verify-update.ps1")])
            .env("DN_CURRENT", &current)
            .env("DN_PACKAGE", path)
            .env("DN_SHA", digest)
            .env("DN_TAG", version)
            .creation_flags(0x08000000)
            .output()
            .map_err(|_| "Windows verification could not start.")?;
        let trusted = match result.status.code() {
            Some(0) if result.stdout.trim_ascii() == b"DynamicNotch-verified" => current == installed,
            Some(10) => false,
            _ => return Err("Update verification failed. Download discarded."),
        };
        Ok(Package { path: path.into(), _guard: guard, trusted })
    }
    pub fn install_on_exit(&self) {
        if self.trusted && std::env::var_os("DN_ISOLATED").is_none() {
            if let Err(err) = Command::new(&self.path)
                .args(["/SILENT", "/NORESTART", "/NOCLOSEAPPLICATIONS", "/SUPPRESSMSGBOXES"])
                .spawn()
            {
                crate::log!("Could not launch update: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_requires_stable_tag_correct_arch_and_digest() {
        let make = |tag: &str, arch: &str, digest: &str| {
            serde_json::to_vec(&serde_json::json!({
                "tag_name":tag,"assets":[{"name":format!("DynamicNotch-Setup-{arch}.exe"),"digest":digest}]
            }))
            .unwrap()
        };
        let hash = format!("sha256:{}", "a".repeat(64));
        for tag in ["v3.1.1/../bad", "v3.1.1-beta", "v3.1.+1", "vv1.2.3"] {
            assert!(Release::parse(&make(tag, ARCH, &hash)).is_none());
        }
        assert!(Release::parse(&make("v3.1.0", ARCH, &hash)).unwrap().downloadable());
        assert!(!Release::parse(&make("v3.1.0", "other", &hash)).unwrap().downloadable());
        assert!(!Release::parse(&make("v3.1.0", ARCH, "bad")).unwrap().downloadable());
        assert!(!Release::parse(&make("v0.1.0", ARCH, &hash)).unwrap().downloadable());
    }
}
