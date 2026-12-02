use std::io::Read;
use std::path::{Path, PathBuf};

use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use crate::assets::{sha256_file, verify_sha256};
use crate::download::{DownloadRequest, Downloader, Progress};

pub const PDFIUM_RELEASE: &str = "chromium/8193";
pub const PDFIUM_LIBRARY_ENV: &str = "LATTICEAI_PDFIUM_LIBRARY";
const MANIFEST: &str = "pdfium.json";
const DOWNLOAD_HOSTS: &[&str] = &["github.com"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfiumBuild {
    pub platform: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    pub library: &'static str,
}

pub const PDFIUM_BUILDS: &[PdfiumBuild] = &[
    PdfiumBuild {
        platform: "mac-arm64",
        sha256: "c300f2e27aa33b08d68ca0170491a0d99197eea932f63b817d57745d0ab22ca0",
        bytes: 3_642_213,
        library: "lib/libpdfium.dylib",
    },
    PdfiumBuild {
        platform: "mac-x64",
        sha256: "01d8ffa1fb48a26ce0a397a10f2e2190be2dafeac66342521e57c9752a4e7cf0",
        bytes: 3_876_449,
        library: "lib/libpdfium.dylib",
    },
    PdfiumBuild {
        platform: "linux-x64",
        sha256: "36c4e0662cd8189e43a67632dc39ed895ff80d68d51213058f17cc2d186845d3",
        bytes: 3_959_400,
        library: "lib/libpdfium.so",
    },
    PdfiumBuild {
        platform: "linux-arm64",
        sha256: "b1277515589da87eff56325f56cbd2cf1c7e5a0cf9ab5ef82af46f3690d36792",
        bytes: 3_820_225,
        library: "lib/libpdfium.so",
    },
    PdfiumBuild {
        platform: "win-x64",
        sha256: "7af887b8d1644395b5b2f536c67e58c8901e6cd5d3ae78b6d1aa94e6cb92017f",
        bytes: 4_052_362,
        library: "bin/pdfium.dll",
    },
];

impl PdfiumBuild {
    pub fn archive_name(&self) -> String {
        format!("pdfium-{}.tgz", self.platform)
    }

    pub fn url(&self) -> String {
        format!(
            "https://github.com/bblanchon/pdfium-binaries/releases/download/{}/{}",
            PDFIUM_RELEASE.replace('/', "%2F"),
            self.archive_name()
        )
    }

    pub fn library_file(&self) -> &'static str {
        self.library.rsplit('/').next().unwrap_or(self.library)
    }
}

pub fn platform_key(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("mac-arm64"),
        ("macos", "x86_64") => Some("mac-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("windows", "x86_64") => Some("win-x64"),
        _ => None,
    }
}

pub fn build_for(os: &str, arch: &str) -> Option<&'static PdfiumBuild> {
    let key = platform_key(os, arch)?;
    PDFIUM_BUILDS.iter().find(|build| build.platform == key)
}

pub fn current_build() -> Option<&'static PdfiumBuild> {
    build_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub fn pdfium_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("engines").join("pdfium")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfiumManifest {
    pub release: String,
    pub platform: String,
    pub archive_sha256: String,
    pub library_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibrarySource {
    Operator(PathBuf),
    Installed {
        path: PathBuf,
        manifest: PdfiumManifest,
    },
}

impl LibrarySource {
    pub fn path(&self) -> &Path {
        match self {
            LibrarySource::Operator(path) => path,
            LibrarySource::Installed { path, .. } => path,
        }
    }
}

fn storage(path: &Path, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{}: {error}", path.display()),
    }
}

pub fn locate(dir: &Path, operator: Option<&Path>) -> Result<LibrarySource, String> {
    if let Some(path) = operator {
        return if path.is_file() {
            Ok(LibrarySource::Operator(path.to_path_buf()))
        } else {
            Err(format!(
                "{PDFIUM_LIBRARY_ENV} points at {}, which is not a file",
                path.display()
            ))
        };
    }
    let build = current_build().ok_or_else(|| {
        format!(
            "no pinned PDFium build for {}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    let manifest_path = dir.join(MANIFEST);
    let raw = std::fs::read(&manifest_path)
        .map_err(|_| "PDFium is not installed; install the pdfium engine first".to_string())?;
    let manifest: PdfiumManifest = serde_json::from_slice(&raw)
        .map_err(|error| format!("{}: {error}", manifest_path.display()))?;
    if manifest.archive_sha256 != build.sha256 || manifest.release != PDFIUM_RELEASE {
        return Err("the installed PDFium build is not the pinned release; reinstall it".into());
    }
    let path = dir.join(build.library_file());
    if !path.is_file() {
        return Err(format!("{} is missing; reinstall PDFium", path.display()));
    }
    Ok(LibrarySource::Installed { path, manifest })
}

pub fn verify(source: &LibrarySource) -> HarnessResult<()> {
    match source {
        LibrarySource::Operator(_) => Ok(()),
        LibrarySource::Installed { path, manifest } => {
            verify_sha256(path, &manifest.library_sha256)
        }
    }
}

pub fn extract_library(archive: &Path, build: &PdfiumBuild, dir: &Path) -> HarnessResult<PathBuf> {
    let file = std::fs::File::open(archive).map_err(|error| storage(archive, error))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let target = dir.join(build.library_file());
    let staging = dir.join(format!("{}.partial", build.library_file()));
    let entries = tar.entries().map_err(|error| storage(archive, error))?;
    for entry in entries {
        let mut entry = entry.map_err(|error| storage(archive, error))?;
        let name = entry
            .path()
            .map_err(|error| storage(archive, error))?
            .to_string_lossy()
            .trim_start_matches("./")
            .to_string();
        if name != build.library {
            continue;
        }
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| storage(archive, error))?;
        std::fs::write(&staging, &bytes).map_err(|error| storage(&staging, error))?;
        std::fs::rename(&staging, &target).map_err(|error| storage(&target, error))?;
        return Ok(target);
    }
    Err(HarnessError::not_found(format!(
        "{} does not contain {}",
        archive.display(),
        build.library
    )))
}

pub fn write_manifest(
    dir: &Path,
    build: &PdfiumBuild,
    library: &Path,
) -> HarnessResult<PdfiumManifest> {
    let manifest = PdfiumManifest {
        release: PDFIUM_RELEASE.to_string(),
        platform: build.platform.to_string(),
        archive_sha256: build.sha256.to_string(),
        library_sha256: sha256_file(library)?,
    };
    let path = dir.join(MANIFEST);
    let body = serde_json::to_vec_pretty(&manifest).map_err(|error| storage(&path, error))?;
    std::fs::write(&path, body).map_err(|error| storage(&path, error))?;
    Ok(manifest)
}

pub async fn install(dir: &Path, progress: Option<Progress<'_>>) -> HarnessResult<PdfiumManifest> {
    let build = current_build().ok_or_else(|| {
        HarnessError::unsupported(format!(
            "PDFium for {}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    })?;
    let downloader = Downloader::new(dir, DOWNLOAD_HOSTS.iter().map(|h| h.to_string()).collect())?;
    let archive = downloader
        .download(
            &DownloadRequest {
                url: build.url(),
                file_name: build.archive_name(),
                sha256: Some(build.sha256.to_string()),
            },
            progress,
        )
        .await?;
    let dir_owned = dir.to_path_buf();
    let archive_path = archive.path.clone();
    tokio::task::spawn_blocking(move || {
        let library = extract_library(&archive_path, build, &dir_owned)?;
        write_manifest(&dir_owned, build, &library)
    })
    .await
    .map_err(|error| HarnessError::internal(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_platform_has_a_pinned_build() {
        for (os, arch) in [
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("windows", "x86_64"),
        ] {
            let build = build_for(os, arch).expect("build");
            assert_eq!(build.sha256.len(), 64);
            assert!(build.url().contains("chromium%2F8193"));
            assert!(build.url().ends_with(&build.archive_name()));
        }
        assert!(build_for("freebsd", "x86_64").is_none());
        assert_eq!(
            build_for("windows", "x86_64").map(PdfiumBuild::library_file),
            Some("pdfium.dll")
        );
    }

    #[test]
    fn locate_explains_missing_and_stale_installs() {
        let dir = tempfile::tempdir().expect("dir");
        let missing = locate(dir.path(), None).expect_err("missing");
        assert!(missing.contains("not installed") || missing.contains("no pinned"));
        let operator = dir.path().join("custom-pdfium");
        assert!(locate(dir.path(), Some(&operator)).is_err());
        std::fs::write(&operator, b"lib").expect("write");
        assert_eq!(
            locate(dir.path(), Some(&operator)).expect("operator"),
            LibrarySource::Operator(operator.clone())
        );
        if let Some(build) = current_build() {
            let stale = PdfiumManifest {
                release: "chromium/1".into(),
                platform: build.platform.into(),
                archive_sha256: build.sha256.into(),
                library_sha256: "0".repeat(64),
            };
            std::fs::write(
                dir.path().join(MANIFEST),
                serde_json::to_vec(&stale).expect("json"),
            )
            .expect("manifest");
            assert!(locate(dir.path(), None)
                .expect_err("stale")
                .contains("pinned"));
        }
    }

    #[test]
    fn the_library_is_extracted_from_the_archive_and_recorded() {
        let dir = tempfile::tempdir().expect("dir");
        let build = &PDFIUM_BUILDS[2];
        let archive = dir.path().join(build.archive_name());
        let file = std::fs::File::create(&archive).expect("archive");
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let payload = b"not really a shared object";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, build.library, &payload[..])
            .expect("append");
        builder.into_inner().expect("finish").finish().expect("gz");
        let library = extract_library(&archive, build, dir.path()).expect("extract");
        assert_eq!(std::fs::read(&library).expect("read"), payload);
        let manifest = write_manifest(dir.path(), build, &library).expect("manifest");
        assert_eq!(manifest.release, PDFIUM_RELEASE);
        assert!(verify(&LibrarySource::Installed {
            path: library.clone(),
            manifest: manifest.clone()
        })
        .is_ok());
        std::fs::write(&library, b"tampered").expect("tamper");
        assert!(verify(&LibrarySource::Installed {
            path: library,
            manifest
        })
        .is_err());
    }
}
