//! GitHub release packages and a curated HTTPS registry. No downloaded code runs here.
use crate::plugins::{Manifest, Plugin, validate_manifest};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions, Permissions},
    io::{Cursor, Read},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{PermissionsExt, symlink},
        },
    },
    path::{Component, Path, PathBuf},
    time::Duration,
};

pub const REGISTRY_URL: &str = "https://turanapp.github.io/registry/registry.json";
const MAX_JSON: u64 = 1024 * 1024;
const MAX_PACKAGE: u64 = 64 * 1024 * 1024;
const MAX_EXPANDED: u64 = 256 * 1024 * 1024;
const RECEIPT: &str = ".turan-install.json";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct Repository(pub String);
impl TryFrom<String> for Repository {
    type Error = String;
    fn try_from(value: String) -> Result<Self> {
        let url = url::Url::parse(value.trim())
            .map_err(|_| "Enter a GitHub repository URL.".to_owned())?;
        let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
        if url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || parts.len() != 2
            || parts.iter().any(|part| {
                part.is_empty()
                    || *part == "."
                    || *part == ".."
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            })
        {
            return Err(
                "Use https://github.com/owner/repository without a branch or query.".into(),
            );
        }
        let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        if repo.is_empty() {
            return Err("Repository name is empty.".into());
        }
        Ok(Self(format!("{}/{}", parts[0], repo).to_lowercase()))
    }
}
impl From<Repository> for String {
    fn from(repo: Repository) -> Self {
        repo.url()
    }
}
impl Repository {
    pub fn url(&self) -> String {
        format!("https://github.com/{}", self.0)
    }
    fn asset(&self, url: &str, tag: &str) -> bool {
        let Ok(url) = url::Url::parse(url) else {
            return false;
        };
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().to_lowercase().starts_with(&format!(
                "/{}/releases/download/{}/",
                self.0,
                tag.to_lowercase()
            ))
    }
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub repository: Repository,
    #[serde(default)]
    pub available: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    schema_version: u32,
    plugins: Vec<RegistryEntry>,
}
#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<GithubAsset>,
}
#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    asset: String,
    sha256: String,
    size: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    schema_version: u32,
    manifest: Value,
    targets: HashMap<String, Package>,
}
#[derive(Clone)]
pub struct Candidate {
    pub repository: Repository,
    pub manifest: Manifest,
    pub official: bool,
    pub notes: String,
    manifest_json: Value,
    package: Package,
    url: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub repository: Repository,
    pub version: String,
    pub permissions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedInstall {
    folder: String,
    repository: Option<Repository>,
}
fn retained_path(root: &Path, id: &str) -> PathBuf {
    root.parent()
        .unwrap_or(root)
        .join("plugin-records")
        .join(format!("{id}.json"))
}
fn retained_install(root: &Path, id: &str) -> Result<Option<RetainedInstall>> {
    let path = retained_path(root, id);
    if !path.exists() {
        return Ok(None);
    }
    let record: RetainedInstall =
        serde_json::from_slice(&limited_file(&path, MAX_JSON)?).map_err(|e| e.to_string())?;
    let relative = safe_relative(&record.folder)?;
    if relative.components().count() != 1 || record.folder.starts_with('.') {
        return Err("Invalid retained installation path.".into());
    }
    Ok(Some(record))
}
fn save_retained(
    root: &Path,
    id: &str,
    directory: &Path,
    repository: Option<&Repository>,
) -> Result<()> {
    let path = retained_path(root, id);
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::set_permissions(parent, Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let record = RetainedInstall {
        folder: directory
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        repository: repository
            .cloned()
            .or(retained_install(root, id)?.and_then(|record| record.repository)),
    };
    let pending = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    fs::write(
        pending.path(),
        serde_json::to_vec(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    pending.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn platform() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-apple-darwin"
    }
}
fn fetch(url: &str, limit: u64) -> Result<Vec<u8>> {
    let parsed = url::Url::parse(url).map_err(|_| "Invalid download URL.")?;
    if parsed.scheme() != "https" {
        return Err("Downloads require HTTPS.".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(if limit <= MAX_JSON {
            15
        } else {
            60
        })))
        .max_redirects(5)
        .https_only(true)
        .build()
        .into();
    let mut response = agent.get(url).header("User-Agent", "Turan-Plugins/1").header("Accept", "application/vnd.github+json").call().map_err(|error| format!("Download failed (check connectivity, release availability or GitHub rate limits): {error}"))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Download exceeds the size limit.".into());
    }
    Ok(bytes)
}
pub fn registry() -> Result<Vec<RegistryEntry>> {
    parse_registry(&fetch(REGISTRY_URL, MAX_JSON)?)
}
fn parse_registry(bytes: &[u8]) -> Result<Vec<RegistryEntry>> {
    let registry: Registry =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid registry: {e}"))?;
    if registry.schema_version != 1 || registry.plugins.len() > 200 {
        return Err("Unsupported or oversized registry.".into());
    }
    let mut ids = HashSet::new();
    let mut repos = HashSet::new();
    for entry in &registry.plugins {
        if entry.id.starts_with('.')
            || entry.id.is_empty()
            || entry.id.len() > 100
            || !entry
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
            || entry.name.trim().is_empty()
            || entry.name.len() > 100
            || entry.description.len() > 1000
            || !ids.insert(&entry.id)
            || !repos.insert(&entry.repository.0)
        {
            return Err("Registry contains invalid or duplicate entries.".into());
        }
    }
    Ok(registry.plugins)
}
pub fn resolve(repository: Repository, official: Option<&RegistryEntry>) -> Result<Candidate> {
    let release: GithubRelease = serde_json::from_slice(&fetch(
        &format!(
            "https://api.github.com/repos/{}/releases/latest",
            repository.0
        ),
        MAX_JSON,
    )?)
    .map_err(|e| e.to_string())?;
    if release.draft
        || release.prerelease
        || release.tag_name.len() > 100
        || !release
            .tag_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return Err("Only stable tagged releases are supported.".into());
    }
    let metadata = release
        .assets
        .iter()
        .find(|a| a.name == "turan-release.json")
        .ok_or("Release is missing turan-release.json. Source archives cannot be installed.")?;
    if !repository.asset(&metadata.browser_download_url, &release.tag_name) {
        return Err("Release metadata must belong to this repository and tag.".into());
    }
    let data: Release = serde_json::from_slice(&fetch(&metadata.browser_download_url, MAX_JSON)?)
        .map_err(|e| format!("Invalid release metadata: {e}"))?;
    candidate_from_release(repository, official, release, data)
}
fn candidate_from_release(
    repository: Repository,
    official: Option<&RegistryEntry>,
    release: GithubRelease,
    data: Release,
) -> Result<Candidate> {
    let manifest: Manifest =
        serde_json::from_value(data.manifest.clone()).map_err(|e| e.to_string())?;
    validate_manifest(&manifest)?;
    let version =
        Version::parse(&manifest.version).map_err(|_| "Plugin version must use SemVer.")?;
    if data.schema_version != 1
        || release.draft
        || release.prerelease
        || !version.pre.is_empty()
        || version
            != Version::parse(
                release
                    .tag_name
                    .strip_prefix('v')
                    .unwrap_or(&release.tag_name),
            )
            .map_err(|_| "Release tag must use SemVer.")?
    {
        return Err("Release tag and manifest version must match.".into());
    }
    if let Some(entry) = official {
        if entry.id != manifest.id || entry.repository != repository || !entry.available {
            return Err("Release does not match the official registry entry.".into());
        }
    }
    let package = data
        .targets
        .get(platform())
        .ok_or("This release has no package for this Mac architecture.")?
        .clone();
    if package.size == 0
        || package.size > MAX_PACKAGE
        || package.sha256.len() != 64
        || !package.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid package checksum or size.".into());
    }
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == package.asset)
        .ok_or("Platform package is missing from this release.")?;
    if !repository.asset(&asset.browser_download_url, &release.tag_name) {
        return Err("Package must belong to the same repository and release.".into());
    }
    Ok(Candidate {
        repository,
        manifest,
        official: official.is_some(),
        notes: release
            .body
            .unwrap_or_default()
            .chars()
            .take(2000)
            .collect(),
        manifest_json: data.manifest,
        package,
        url: asset.browser_download_url.clone(),
    })
}
pub fn receipt(directory: &Path) -> Result<Option<Receipt>> {
    let path = directory.join(RECEIPT);
    if !path.exists() {
        return Ok(None);
    }
    let bytes = limited_file(&path, MAX_JSON)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("Invalid installation receipt: {e}"))
}
fn limited_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err("Expected a bounded regular file.".into());
    }
    fs::read(path).map_err(|e| e.to_string())
}
pub fn data_directory(directory: &Path) -> PathBuf {
    directory
        .parent()
        .unwrap_or(directory)
        .parent()
        .unwrap_or(directory)
        .join("plugin-data")
        .join(directory.file_name().unwrap_or_default())
}
fn lock(root: &Path) -> Result<File> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".install.lock"))
        .map_err(|e| e.to_string())?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("Another plugin operation is running. Retry shortly.".into());
    }
    Ok(file)
}
fn safe_relative(path: &str) -> Result<PathBuf> {
    let path = Path::new(path);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Package contains an unsafe path.".into());
    }
    Ok(path.to_path_buf())
}
fn unpack(bytes: &[u8], destination: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > 256 {
        return Err("Package contains too many files.".into());
    }
    let mut total = 0u64;
    let mut paths = HashSet::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let relative = safe_relative(file.name().trim_end_matches('/'))?;
        let first = relative.components().next().unwrap().as_os_str();
        if first == ".state"
            || first == RECEIPT
            || relative
                .components()
                .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        {
            return Err("Package contains reserved or hidden files.".into());
        }
        if !paths.insert(relative.to_string_lossy().to_lowercase()) {
            return Err("Package has duplicate paths.".into());
        }
        let mode = file.unix_mode().unwrap_or(0o100644);
        let kind = mode & u32::from(libc::S_IFMT);
        if kind != 0 && kind != u32::from(libc::S_IFREG) && kind != u32::from(libc::S_IFDIR) {
            return Err("Package links and special files are not allowed.".into());
        }
        total = total
            .checked_add(file.size())
            .ok_or("Package is too large.")?;
        if total > MAX_EXPANDED {
            return Err("Expanded package exceeds 256 MiB.".into());
        }
        let path = destination.join(relative);
        if file.is_dir() {
            fs::create_dir_all(path).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let copied = std::io::copy(&mut (&mut file).take(MAX_EXPANDED + 1), &mut output)
            .map_err(|e| e.to_string())?;
        if copied != file.size() {
            return Err("Invalid expanded file size.".into());
        }
        output.sync_all().map_err(|e| e.to_string())?;
        fs::set_permissions(
            path,
            Permissions::from_mode(if mode & 0o111 != 0 { 0o755 } else { 0o644 }),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
fn validate_package(path: &Path, candidate: &Candidate) -> Result<()> {
    let value: Value =
        serde_json::from_slice(&limited_file(&path.join("turan-plugin.json"), 64 * 1024)?)
            .map_err(|e| e.to_string())?;
    if value != candidate.manifest_json {
        return Err("Package manifest differs from the reviewed release.".into());
    }
    let executable = candidate.manifest.entrypoint[0]
        .strip_prefix("./")
        .ok_or("Online packages must bundle a relative executable (./name).")?;
    let executable = path.join(safe_relative(executable)?);
    let metadata =
        fs::symlink_metadata(executable).map_err(|_| "Package executable is missing.")?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err("Package executable is not an executable regular file.".into());
    }
    Ok(())
}
fn migrate_state(directory: &Path) -> Result<()> {
    let data = data_directory(directory);
    fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    fs::set_permissions(&data, Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let old = directory.join(".state");
    let target = data.join("state");
    if let Ok(meta) = fs::symlink_metadata(&old) {
        if meta.is_symlink() {
            if fs::read_link(&old).map_err(|e| e.to_string())? != target {
                return Err("Existing state link points outside managed data.".into());
            }
        } else {
            if !meta.is_dir() || target.exists() {
                return Err("State migration conflict; existing data was left untouched.".into());
            }
            fs::rename(&old, &target).map_err(|e| e.to_string())?;
            if let Err(e) = symlink(&target, &old) {
                let _ = fs::rename(&target, &old);
                return Err(e.to_string());
            }
        }
    }
    fs::create_dir_all(target).map_err(|e| e.to_string())?;
    Ok(())
}
fn swap(left: &Path, right: &Path) -> Result<()> {
    let left = std::ffi::CString::new(left.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let right = std::ffi::CString::new(right.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            left.as_ptr(),
            libc::AT_FDCWD,
            right.as_ptr(),
            libc::RENAME_SWAP,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
fn backup_path(root: &Path, directory: &Path) -> PathBuf {
    root.parent()
        .unwrap_or(root)
        .join("plugin-backups")
        .join(directory.file_name().unwrap_or_default())
}
pub fn has_backup(directory: &Path) -> bool {
    directory.parent().is_some_and(|root| {
        backup_path(root, directory)
            .join("turan-plugin.json")
            .is_file()
    })
}
pub fn install(root: &Path, candidate: &Candidate, existing: Option<&Plugin>) -> Result<()> {
    let bytes = fetch(&candidate.url, MAX_PACKAGE)?;
    install_bytes(root, candidate, existing, &bytes)
}
fn install_bytes(
    root: &Path,
    candidate: &Candidate,
    existing: Option<&Plugin>,
    bytes: &[u8],
) -> Result<()> {
    validate_manifest(&candidate.manifest)?;
    if candidate.manifest.id.starts_with('.') {
        return Err("Plugin IDs cannot start with a dot.".into());
    }
    if bytes.len() as u64 != candidate.package.size
        || format!("{:x}", Sha256::digest(bytes)) != candidate.package.sha256.to_lowercase()
    {
        return Err("Package size or SHA-256 verification failed.".into());
    }
    let _lock = lock(root)?;
    let retained = retained_install(root, &candidate.manifest.id)?;
    if retained
        .as_ref()
        .and_then(|record| record.repository.as_ref())
        .is_some_and(|repository| *repository != candidate.repository)
    {
        return Err(
            "Retained settings belong to a different repository. Use a separate plugin identity."
                .into(),
        );
    }
    let destination = existing.map(|p| p.directory.clone()).unwrap_or_else(|| {
        root.join(
            retained
                .as_ref()
                .map(|record| record.folder.as_str())
                .unwrap_or(&candidate.manifest.id),
        )
    });
    if destination.parent() != Some(root) || destination.is_symlink() {
        return Err(
            "Only plugin folders directly inside the installation directory can be managed.".into(),
        );
    }
    if let Some(plugin) = existing {
        let current: Manifest = serde_json::from_slice(&limited_file(
            &destination.join("turan-plugin.json"),
            64 * 1024,
        )?)
        .map_err(|e| e.to_string())?;
        if current.id != candidate.manifest.id || current.version != plugin.manifest.version {
            return Err("Installed plugin changed; review the update again.".into());
        }
        let next = Version::parse(&candidate.manifest.version).map_err(|e| e.to_string())?;
        let installed =
            Version::parse(&current.version).map_err(|_| "Installed version is not SemVer.")?;
        let record = receipt(&destination)?;
        if next < installed || (next == installed && record.is_some()) {
            return Err("The release is not newer than the installed version.".into());
        }
        if let Some(receipt) = record {
            if receipt.repository != candidate.repository {
                return Err("Update source differs from the installed repository.".into());
            }
        }
    } else if destination.exists() {
        return Err("Plugin folder already exists; nothing was overwritten.".into());
    }
    // Prevent duplicate identities / keywords across differently named local folders.
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path == destination || !path.is_dir() {
            continue;
        }
        if let Ok(bytes) = limited_file(&path.join("turan-plugin.json"), 64 * 1024) {
            if let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) {
                if manifest.id == candidate.manifest.id
                    || manifest.commands.iter().any(|a| {
                        candidate
                            .manifest
                            .commands
                            .iter()
                            .any(|b| a.keyword == b.keyword)
                    })
                {
                    return Err("Another installed plugin uses this ID or command keyword.".into());
                }
            }
        }
    }
    let retained_source = data_directory(&destination).join("source.json");
    if retained_source.exists() {
        let source: Repository = serde_json::from_slice(&limited_file(&retained_source, MAX_JSON)?)
            .map_err(|e| e.to_string())?;
        if source != candidate.repository {
            return Err("Retained plugin data belongs to a different repository. Source changes require a separate plugin identity.".into());
        }
    }
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(root)
        .map_err(|e| e.to_string())?;
    unpack(bytes, stage.path())?;
    validate_package(stage.path(), candidate)?;
    let record = Receipt {
        repository: candidate.repository.clone(),
        version: candidate.manifest.version.clone(),
        permissions: candidate.manifest.permissions.clone(),
    };
    fs::write(
        stage.path().join(RECEIPT),
        serde_json::to_vec(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if existing.is_some() {
        migrate_state(&destination)?;
    } else {
        fs::create_dir_all(data_directory(&destination).join("state"))
            .map_err(|e| e.to_string())?;
        fs::set_permissions(data_directory(&destination), Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    fs::write(
        &retained_source,
        serde_json::to_vec(&candidate.repository).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    symlink(
        data_directory(&destination).join("state"),
        stage.path().join(".state"),
    )
    .map_err(|e| e.to_string())?;
    save_retained(
        root,
        &candidate.manifest.id,
        &destination,
        Some(&candidate.repository),
    )?;
    if existing.is_some() {
        let backup = backup_path(root, &destination);
        fs::create_dir_all(backup.parent().unwrap()).map_err(|e| e.to_string())?;
        // Do housekeeping before activation, leaving the active version intact on errors.
        if backup.exists() {
            fs::remove_dir_all(&backup).map_err(|e| e.to_string())?;
        }
        swap(stage.path(), &destination)?;
        if let Err(error) = fs::rename(stage.path(), &backup) {
            if swap(stage.path(), &destination).is_err() {
                let _ = stage.keep();
                return Err(format!(
                    "Update activated but backup failed: {error}. Previous package retained in staging."
                ));
            }
            return Err(format!("Update rolled back because backup failed: {error}"));
        }
    } else {
        fs::rename(stage.path(), destination).map_err(|e| e.to_string())?;
    }
    Ok(())
}
pub fn rollback(plugin: &Plugin) -> Result<()> {
    let root = plugin.directory.parent().ok_or("Invalid plugin folder.")?;
    let _lock = lock(root)?;
    let backup = backup_path(root, &plugin.directory);
    let manifest: Manifest =
        serde_json::from_slice(&limited_file(&backup.join("turan-plugin.json"), 64 * 1024)?)
            .map_err(|e| e.to_string())?;
    validate_manifest(&manifest)?;
    if manifest.id != plugin.manifest.id {
        return Err("Backup identity does not match.".into());
    }
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path == plugin.directory {
            continue;
        }
        if let Ok(bytes) = limited_file(&path.join("turan-plugin.json"), 64 * 1024) {
            if let Ok(other) = serde_json::from_slice::<Manifest>(&bytes) {
                if other
                    .commands
                    .iter()
                    .any(|a| manifest.commands.iter().any(|b| a.keyword == b.keyword))
                {
                    return Err("A different plugin now uses a command from this backup. Disable and remove the conflicting plugin before restoring.".into());
                }
            }
        }
    }
    swap(&plugin.directory, &backup)
}
pub fn uninstall(root: &Path, plugin: &Plugin) -> Result<PathBuf> {
    if plugin.directory.parent() != Some(root) || plugin.directory.is_symlink() {
        return Err("Only folders directly inside Turan's plugin directory can be removed.".into());
    }
    let _lock = lock(root)?;
    let current: Manifest = serde_json::from_slice(&limited_file(
        &plugin.directory.join("turan-plugin.json"),
        64 * 1024,
    )?)
    .map_err(|e| e.to_string())?;
    if current.id != plugin.manifest.id || current.version != plugin.manifest.version {
        return Err("Installed plugin changed; review removal again.".into());
    }
    let record = receipt(&plugin.directory)?;
    migrate_state(&plugin.directory)?;
    save_retained(
        root,
        &current.id,
        &plugin.directory,
        record.as_ref().map(|record| &record.repository),
    )?;
    let removed = root.parent().unwrap_or(root).join("plugin-removed");
    fs::create_dir_all(&removed).map_err(|e| e.to_string())?;
    fs::set_permissions(&removed, Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let archive = tempfile::Builder::new()
        .prefix(&format!("{}-", current.id))
        .tempdir_in(removed)
        .map_err(|e| e.to_string())?
        .keep();
    let backup = backup_path(root, &plugin.directory);
    if backup.exists() {
        fs::rename(&backup, archive.join("previous")).map_err(|e| e.to_string())?;
    }
    if let Err(error) = fs::rename(&plugin.directory, archive.join("package")) {
        if archive.join("previous").exists() {
            let _ = fs::rename(archive.join("previous"), backup);
        }
        return Err(error.to_string());
    }
    Ok(archive)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAvailability {
    Update,
    Connect,
    Current,
    Ahead,
}
pub fn update_availability(plugin: &Plugin, candidate: &Candidate) -> Result<UpdateAvailability> {
    if plugin.manifest.id != candidate.manifest.id {
        return Err("Release identity does not match the installed plugin.".into());
    }
    let record = receipt(&plugin.directory)?;
    if record
        .as_ref()
        .is_some_and(|record| record.repository != candidate.repository)
    {
        return Err("Update source differs from the installed repository.".into());
    }
    let next = Version::parse(&candidate.manifest.version)
        .map_err(|_| "Release version is not SemVer.")?;
    let current =
        Version::parse(&plugin.manifest.version).map_err(|_| "Installed version is not SemVer.")?;
    Ok(if next > current {
        UpdateAvailability::Update
    } else if next < current {
        UpdateAvailability::Ahead
    } else if record.is_none() {
        UpdateAvailability::Connect
    } else {
        UpdateAvailability::Current
    })
}
pub fn check_update(
    plugin: &Plugin,
    catalog: &[RegistryEntry],
) -> Result<Option<(Candidate, UpdateAvailability)>> {
    let record = receipt(&plugin.directory)?;
    let repository = record.map(|record| record.repository).or_else(|| {
        catalog
            .iter()
            .find(|entry| entry.id == plugin.manifest.id && entry.available)
            .map(|entry| entry.repository.clone())
    });
    let Some(repository) = repository else {
        return Ok(None);
    };
    let official = catalog.iter().find(|entry| {
        entry.id == plugin.manifest.id && entry.available && entry.repository == repository
    });
    let candidate = resolve(repository, official)?;
    let status = update_availability(plugin, &candidate)?;
    Ok(Some((candidate, status)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    fn manifest(version: &str) -> Value {
        json!({"api_version":1,"id":"test.plugin","name":"Test Plugin","version":version,"description":"Test","permissions":["network:example.com"],"entrypoint":["./plugin"],"commands":[{"id":"open","title":"Open Test","keyword":"test-plugin"}]})
    }
    fn archive(files: Vec<(&str, Vec<u8>, u32)>) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes, mode) in files {
            zip.start_file(name, SimpleFileOptions::default().unix_permissions(mode))
                .unwrap();
            zip.write_all(&bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    fn candidate(version: &str) -> (Candidate, Vec<u8>) {
        let value = manifest(version);
        let bytes = archive(vec![
            (
                "turan-plugin.json",
                serde_json::to_vec(&value).unwrap(),
                0o644,
            ),
            ("plugin", b"#!/bin/sh\nexit 1\n".to_vec(), 0o755),
        ]);
        (
            Candidate {
                repository: Repository::try_from("https://github.com/example/plugin".to_owned())
                    .unwrap(),
                manifest: serde_json::from_value(value.clone()).unwrap(),
                official: false,
                notes: String::new(),
                manifest_json: value,
                package: Package {
                    asset: "plugin.zip".into(),
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                    size: bytes.len() as u64,
                },
                url: "https://github.com/example/plugin/releases/download/v1.0.0/plugin.zip".into(),
            },
            bytes,
        )
    }
    fn installed(directory: PathBuf) -> Plugin {
        Plugin {
            manifest: serde_json::from_slice(
                &fs::read(directory.join("turan-plugin.json")).unwrap(),
            )
            .unwrap(),
            directory,
            enabled: false,
            preferences: Default::default(),
            session: crate::plugin_security::Session::new(),
        }
    }
    fn root() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("plugins");
        fs::create_dir(&root).unwrap();
        (temp, root)
    }
    #[test]
    fn repository_urls_are_strict_and_canonical() {
        let repo = Repository::try_from("https://github.com/Owner/Repo.git/".to_owned()).unwrap();
        assert_eq!(repo.0, "owner/repo");
        for invalid in [
            "http://github.com/a/b",
            "https://github.com/a/b/tree/main",
            "https://github.com.evil/a/b",
            "https://github.com/a/b?x=1",
            "https://user@github.com/a/b",
            "https://github.com/a/%62",
            "file:///tmp/plugin",
        ] {
            assert!(
                Repository::try_from(invalid.to_owned()).is_err(),
                "{invalid}"
            );
        }
        assert!(repo.asset(
            "https://github.com/owner/repo/releases/download/v1.0.0/package.zip",
            "v1.0.0"
        ));
        assert!(!repo.asset(
            "https://github.com/other/repo/releases/download/v1.0.0/package.zip",
            "v1.0.0"
        ));
    }
    #[test]
    fn registry_rejects_unsupported_duplicate_or_invalid_entries() {
        let entry = json!({"id":"test.plugin","name":"Test","description":"A test","repository":"https://github.com/example/plugin","available":false});
        assert_eq!(
            parse_registry(
                &serde_json::to_vec(&json!({"schema_version":1,"plugins":[entry.clone()]}))
                    .unwrap()
            )
            .unwrap()
            .len(),
            1
        );
        assert!(
            parse_registry(
                &serde_json::to_vec(&json!({"schema_version":1,"plugins":[entry.clone(),entry]}))
                    .unwrap()
            )
            .is_err()
        );
        assert!(parse_registry(br#"{"schema_version":2,"plugins":[]}"#).is_err());
    }
    #[test]
    fn install_update_rollback_and_removal_preserve_data() {
        let (_temp, root) = root();
        let (first, bytes) = candidate("1.0.0");
        install_bytes(&root, &first, None, &bytes).unwrap();
        let directory = root.join("test.plugin");
        let state = data_directory(&directory).join("state");
        fs::write(directory.join(".state/history.json"), "private history").unwrap();
        assert_eq!(receipt(&directory).unwrap().unwrap().version, "1.0.0");
        let plugin = installed(directory.clone());
        let (second, bytes) = candidate("1.1.0");
        install_bytes(&root, &second, Some(&plugin), &bytes).unwrap();
        assert!(has_backup(&directory));
        assert_eq!(installed(directory.clone()).manifest.version, "1.1.0");
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "private history"
        );
        rollback(&installed(directory.clone())).unwrap();
        assert_eq!(installed(directory.clone()).manifest.version, "1.0.0");
        uninstall(&root, &installed(directory.clone())).unwrap();
        assert!(!directory.exists());
        assert_eq!(
            fs::read_to_string(state.join("history.json")).unwrap(),
            "private history"
        );
        assert!(!backup_path(&root, &directory).exists());
    }
    #[test]
    fn legacy_state_migrates_without_changing_directory_identity() {
        let (_temp, root) = root();
        let directory = root.join("legacy-folder");
        fs::create_dir_all(directory.join(".state")).unwrap();
        fs::write(
            directory.join("turan-plugin.json"),
            serde_json::to_vec(&manifest("0.9.0")).unwrap(),
        )
        .unwrap();
        fs::write(directory.join(".state/history.json"), "legacy").unwrap();
        let plugin = installed(directory.clone());
        let (next, bytes) = candidate("1.0.0");
        install_bytes(&root, &next, Some(&plugin), &bytes).unwrap();
        assert!(directory.join(".state").is_symlink());
        assert!(has_backup(&directory));
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "legacy"
        );
        rollback(&installed(directory.clone())).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "legacy"
        );
        // Restore the managed package, remove it, then reinstall at the same canonical path.
        rollback(&installed(directory.clone())).unwrap();
        uninstall(&root, &installed(directory.clone())).unwrap();
        let (reinstall, bytes) = candidate("1.1.0");
        install_bytes(&root, &reinstall, None, &bytes).unwrap();
        assert_eq!(installed(directory.clone()).manifest.version, "1.1.0");
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "legacy"
        );
        assert!(!root.join("test.plugin").exists());
    }
    #[test]
    fn corrupt_packages_and_manifest_mismatch_leave_active_installation_untouched() {
        let (_temp, root) = root();
        let (first, bytes) = candidate("1.0.0");
        install_bytes(&root, &first, None, &bytes).unwrap();
        let directory = root.join("test.plugin");
        let plugin = installed(directory.clone());
        let original = fs::read(directory.join("turan-plugin.json")).unwrap();
        let (mut next, bytes) = candidate("1.1.0");
        assert!(install_bytes(&root, &next, Some(&plugin), b"corrupt").is_err());
        next.manifest_json["name"] = json!("Unexpected");
        assert!(install_bytes(&root, &next, Some(&plugin), &bytes).is_err());
        assert_eq!(
            fs::read(directory.join("turan-plugin.json")).unwrap(),
            original
        );
    }
    #[test]
    fn source_changes_downgrades_and_stale_updates_are_rejected() {
        let (_temp, root) = root();
        let (first, bytes) = candidate("1.0.0");
        install_bytes(&root, &first, None, &bytes).unwrap();
        let plugin = installed(root.join("test.plugin"));
        assert!(install_bytes(&root, &first, Some(&plugin), &bytes).is_err());
        let (mut next, bytes) = candidate("1.1.0");
        next.repository =
            Repository::try_from("https://github.com/other/plugin".to_owned()).unwrap();
        assert!(install_bytes(&root, &next, Some(&plugin), &bytes).is_err());
        next.repository = first.repository;
        let mut stale = plugin.clone();
        stale.manifest.version = "0.1.0".into();
        assert!(install_bytes(&root, &next, Some(&stale), &bytes).is_err());
    }
    #[test]
    fn archives_reject_traversal_hidden_state_and_duplicate_paths() {
        for name in [
            "../escape",
            "/tmp/escape",
            ".state/history.json",
            ".turan-install.json",
            "folder/.hidden",
            "folder/../../escape",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let bytes = archive(vec![(name, b"bad".to_vec(), 0o644)]);
            assert!(unpack(&bytes, temp.path()).is_err(), "{name}");
        }
        let temp = tempfile::tempdir().unwrap();
        let bytes = archive(vec![("File", vec![], 0o644), ("file", vec![], 0o644)]);
        assert!(unpack(&bytes, temp.path()).is_err());
    }
    #[test]
    fn archives_reject_symlinks() {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.add_symlink("link", "/tmp/escape", SimpleFileOptions::default())
            .unwrap();
        let bytes = zip.finish().unwrap().into_inner();
        let temp = tempfile::tempdir().unwrap();
        assert!(unpack(&bytes, temp.path()).is_err());
    }
    #[test]
    fn manager_lock_prevents_concurrent_writes() {
        let (_temp, root) = root();
        let _guard = lock(&root).unwrap();
        let (first, bytes) = candidate("1.0.0");
        assert!(
            install_bytes(&root, &first, None, &bytes)
                .unwrap_err()
                .contains("Another plugin operation")
        );
    }
    #[test]
    fn release_review_checks_identity_version_architecture_and_asset_origin() {
        fn release(version: &str, url: &str, target: &str) -> (GithubRelease, Release) {
            let github = serde_json::from_value(json!({"tag_name":"v1.0.0","draft":false,"prerelease":false,"assets":[{"name":"plugin.zip","browser_download_url":url}]})).unwrap();
            let metadata = serde_json::from_value(json!({"schema_version":1,"manifest":manifest(version),"targets":{(target):{"asset":"plugin.zip","size":100,"sha256":"a".repeat(64)}}})).unwrap();
            (github, metadata)
        }
        let repo = Repository::try_from("https://github.com/example/plugin".to_owned()).unwrap();
        let url = "https://github.com/example/plugin/releases/download/v1.0.0/plugin.zip";
        let entry = RegistryEntry {
            id: "test.plugin".into(),
            name: "Test".into(),
            description: String::new(),
            repository: repo.clone(),
            available: true,
        };
        let (github, metadata) = release("1.0.0", url, platform());
        assert!(
            candidate_from_release(repo.clone(), Some(&entry), github, metadata)
                .unwrap()
                .official
        );
        let mut mismatch = entry.clone();
        mismatch.id = "other.plugin".into();
        let (github, metadata) = release("1.0.0", url, platform());
        assert!(candidate_from_release(repo.clone(), Some(&mismatch), github, metadata).is_err());
        for (version, asset, target) in [
            ("2.0.0", url, platform()),
            ("1.0.0", url, "unsupported-architecture"),
            (
                "1.0.0",
                "https://github.com/other/plugin/releases/download/v1.0.0/plugin.zip",
                platform(),
            ),
            ("1.0.0-beta.1", url, platform()),
        ] {
            let (github, metadata) = release(version, asset, target);
            assert!(candidate_from_release(repo.clone(), None, github, metadata).is_err());
        }
    }
    #[test]
    fn retained_data_cannot_be_reclaimed_by_another_repository() {
        let (_temp, root) = root();
        let (first, bytes) = candidate("1.0.0");
        install_bytes(&root, &first, None, &bytes).unwrap();
        let directory = root.join("test.plugin");
        fs::write(directory.join(".state/private.txt"), "keep").unwrap();
        uninstall(&root, &installed(directory.clone())).unwrap();
        let (mut next, bytes) = candidate("1.1.0");
        next.repository =
            Repository::try_from("https://github.com/other/plugin".to_owned()).unwrap();
        assert!(install_bytes(&root, &next, None, &bytes).is_err());
        assert_eq!(
            fs::read_to_string(data_directory(&directory).join("state/private.txt")).unwrap(),
            "keep"
        );
        assert!(!directory.exists());
    }
    #[test]
    #[ignore = "Requires the published official registry and an available package for this Mac"]
    fn published_official_deepseek_package_installs_without_execution() {
        let catalog = registry().unwrap();
        let entry = catalog
            .iter()
            .find(|entry| entry.id == "turan.deepseek" && entry.available)
            .expect("DeepSeek must be available in the published registry");
        let candidate = resolve(entry.repository.clone(), Some(entry)).unwrap();
        assert!(candidate.official);
        let (_temp, root) = root();
        install(&root, &candidate, None).unwrap();
        let directory = root.join("turan.deepseek");
        let plugin = installed(directory.clone());
        assert_eq!(plugin.manifest.version, candidate.manifest.version);
        assert_eq!(
            receipt(&directory).unwrap().unwrap().repository,
            entry.repository
        );
        assert!(directory.join(".state").is_symlink());
        assert_eq!(
            fs::read_dir(data_directory(&directory).join("state"))
                .unwrap()
                .count(),
            0
        );
    }
    #[test]
    fn removing_a_local_plugin_archives_files_and_reinstall_retains_identity() {
        let (_temp, root) = root();
        let directory = root.join("local-plugin");
        fs::create_dir_all(directory.join(".state")).unwrap();
        fs::write(
            directory.join("turan-plugin.json"),
            serde_json::to_vec(&manifest("1.0.0")).unwrap(),
        )
        .unwrap();
        fs::write(directory.join(".state/history.json"), "conversation").unwrap();
        fs::write(directory.join("custom-data.txt"), "custom local data").unwrap();
        let archive = uninstall(&root, &installed(directory.clone())).unwrap();
        assert!(!directory.exists());
        assert_eq!(
            fs::read_to_string(archive.join("package/custom-data.txt")).unwrap(),
            "custom local data"
        );
        assert_eq!(
            fs::read_to_string(archive.join("package/.state/history.json")).unwrap(),
            "conversation"
        );
        assert!(
            retained_install(&root, "test.plugin")
                .unwrap()
                .unwrap()
                .repository
                .is_none()
        );
        let (release, bytes) = candidate("1.0.0");
        install_bytes(&root, &release, None, &bytes).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "conversation"
        );
        assert_eq!(
            receipt(&directory).unwrap().unwrap().repository,
            release.repository
        );
        assert!(!root.join("test.plugin").exists());
    }
    #[test]
    fn local_same_version_adoption_connects_updates_and_preserves_data() {
        let (_temp, root) = root();
        let directory = root.join("local-plugin");
        fs::create_dir(&directory).unwrap();
        let (release, bytes) = candidate("1.0.0");
        unpack(&bytes, &directory).unwrap();
        fs::create_dir(directory.join(".state")).unwrap();
        fs::write(directory.join(".state/history.json"), "keep").unwrap();
        let local = installed(directory.clone());
        assert_eq!(
            update_availability(&local, &release).unwrap(),
            UpdateAvailability::Connect
        );
        let (older, older_bytes) = candidate("0.9.0");
        assert_eq!(
            update_availability(&local, &older).unwrap(),
            UpdateAvailability::Ahead
        );
        assert!(install_bytes(&root, &older, Some(&local), &older_bytes).is_err());
        install_bytes(&root, &release, Some(&local), &bytes).unwrap();
        let managed = installed(directory.clone());
        assert_eq!(
            update_availability(&managed, &release).unwrap(),
            UpdateAvailability::Current
        );
        assert!(install_bytes(&root, &release, Some(&managed), &bytes).is_err());
        assert_eq!(
            fs::read_to_string(directory.join(".state/history.json")).unwrap(),
            "keep"
        );
        let (newer, _) = candidate("1.1.0");
        assert_eq!(
            update_availability(&managed, &newer).unwrap(),
            UpdateAvailability::Update
        );
    }
    #[test]
    fn local_removal_rejects_paths_outside_the_plugin_root() {
        let (_temp, root) = root();
        let outside = tempfile::tempdir().unwrap();
        fs::write(
            outside.path().join("turan-plugin.json"),
            serde_json::to_vec(&manifest("1.0.0")).unwrap(),
        )
        .unwrap();
        assert!(uninstall(&root, &installed(outside.path().to_path_buf())).is_err());
        assert!(outside.path().join("turan-plugin.json").exists());
    }
}
