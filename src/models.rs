use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use flate2::read::GzDecoder;
use ort::session::Session;
use pdfium_render::prelude::Pdfium;
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::RecModel;

const HF_PRIMARY: &str = "https://huggingface.co";
const HF_MIRROR: &str = "https://hf-mirror.com";
const DICT_PRIMARY: &str = "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/main/ppocr/utils/dict/ppocrv5_dict.txt";
const DICT_MIRROR: &str =
    "https://cdn.jsdelivr.net/gh/PaddlePaddle/PaddleOCR@main/ppocr/utils/dict/ppocrv5_dict.txt";
const PDFIUM_RELEASE: &str =
    "https://github.com/bblanchon/pdfium-binaries/releases/latest/download";

const TABLE_DETECTION: [ModelFile; 4] = [
    ModelFile {
        path: "tatr/detection/model.onnx",
        bytes: 2_417_482,
        sha256: "5ff1ce079a5e213d96b8bcb1fc32edcca3f31f5ecf14b8bca0e872811f2a4003",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/detection/model.onnx",
    },
    ModelFile {
        path: "tatr/detection/model.onnx.data",
        bytes: 115_277_824,
        sha256: "f697d122334a94394f440fe3502db502cb06a42a3cc77bd349eb2fceadbef06e",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/detection/model.onnx.data",
    },
    ModelFile {
        path: "tatr/detection/config.json",
        bytes: 77_176,
        sha256: "36681fe7d60fe18ee72de10ee8e3ef27328db0f29b1da8a7d419764fab7c37c3",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/detection/config.json",
    },
    ModelFile {
        path: "tatr/detection/preprocessor_config.json",
        bytes: 480,
        sha256: "0a2867f42266778bf001854b38710dae46244cf135e6cce55b084a6c4beb7df1",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/detection/preprocessor_config.json",
    },
];
const TABLE_STRUCTURE: [ModelFile; 4] = [
    ModelFile {
        path: "tatr/structure/model.onnx",
        bytes: 2_420_368,
        sha256: "6d446a83cb32a928e02cf3d0875051e513e5fb8295b7c8763d1e28b52b31b631",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/structure/model.onnx",
    },
    ModelFile {
        path: "tatr/structure/model.onnx.data",
        bytes: 115_408_896,
        sha256: "68d8c03c7cbae9d216703103c9134f98030aef8bc417d2e54a358c6f838b2c7e",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/structure/model.onnx.data",
    },
    ModelFile {
        path: "tatr/structure/config.json",
        bytes: 77_425,
        sha256: "184496b7d3748d5080c2cff6e12da1b5d8e13f514167ff69bacef35d301eb7c3",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/structure/config.json",
    },
    ModelFile {
        path: "tatr/structure/preprocessor_config.json",
        bytes: 480,
        sha256: "0a2867f42266778bf001854b38710dae46244cf135e6cce55b084a6c4beb7df1",
        hf_path: "welcomyou/gmft-tatr-onnx/resolve/main/gmft_onnx/structure/preprocessor_config.json",
    },
];
const TEXT_DETECTION: ModelFile = ModelFile {
    path: "ocr/det/model.onnx",
    bytes: 4_745_517,
    sha256: "30a86f5731181461d08021402766601e4302a9b9b9666be8aff402696339cdff",
    hf_path: "deepghs/paddleocr/resolve/main/det/ch_PP-OCRv4_det/model.onnx",
};
const TEXT_MOBILE: ModelFile = ModelFile {
    path: "ocr/rec/model.onnx",
    bytes: 16_631_306,
    sha256: "5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5",
    hf_path: "breezedeus/cnocr-ppocr-ch_PP-OCRv5/resolve/main/ch_PP-OCRv5_rec_infer.onnx",
};
const TEXT_SERVER: ModelFile = ModelFile {
    path: "ocr/rec-server/model.onnx",
    bytes: 84_577_022,
    sha256: "e09385400eaaaef34ceff54aeb7c4f0f1fe014c27fa8b9905d4709b65746562a",
    hf_path: "breezedeus/cnocr-ppocr-ch_PP-OCRv5_server/resolve/main/ch_PP-OCRv5_server_rec_infer.onnx",
};
const DICTIONARY: ModelFile = ModelFile {
    path: "ocr/rec/dict.txt",
    bytes: 74_012,
    sha256: "a38bf231f5fae410f8f1b35998ea2bf640747f029e81a30f5026dfd150f6a357",
    hf_path: "",
};

struct ModelFile {
    path: &'static str,
    bytes: u64,
    sha256: &'static str,
    hf_path: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) enum ModelSet {
    Core,
    All,
}

fn model_files(set: ModelSet) -> impl Iterator<Item = &'static ModelFile> {
    TABLE_DETECTION
        .iter()
        .chain(&TABLE_STRUCTURE)
        .chain([&TEXT_DETECTION, &TEXT_SERVER, &DICTIONARY])
        .chain(match set {
            ModelSet::Core => None,
            ModelSet::All => Some(&TEXT_MOBILE),
        })
}

#[derive(Clone, Copy)]
pub(crate) enum Network {
    TableDetection,
    TableStructure,
    TextDetection,
    TextRecognition(RecModel),
}

pub(crate) enum ModelStatus {
    Valid,
    Missing,
    Invalid(anyhow::Error),
}

pub(crate) struct Cache {
    root: PathBuf,
    models: PathBuf,
    agent: Agent,
}

impl Cache {
    pub(crate) fn new(models_override: Option<&Path>) -> Result<Self> {
        let root = path_env("PDF_STRUCTURE_CACHE_DIR")
            .or_else(|| dirs::home_dir().map(|home| home.join(".cache/pdf-structure")))
            .context("cannot determine the cache directory; set PDF_STRUCTURE_CACHE_DIR")?;
        let models = models_override
            .map(Path::to_path_buf)
            .or_else(|| path_env("PDF_STRUCTURE_MODELS_DIR"))
            .unwrap_or_else(|| root.join("models/v1"));
        let agent = Agent::new_with_config(
            Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(5)))
                .timeout_global(Some(Duration::from_secs(600)))
                .build(),
        );
        Ok(Self {
            root,
            models,
            agent,
        })
    }

    pub(crate) fn models_path(&self) -> &Path {
        &self.models
    }

    pub(crate) fn check(
        &self,
        set: ModelSet,
    ) -> impl Iterator<Item = (&'static str, ModelStatus)> + '_ {
        model_files(set).map(|file| (file.path, check_file(&self.models.join(file.path), file)))
    }

    pub(crate) fn pull(&self, set: ModelSet) -> Result<()> {
        for file in model_files(set) {
            self.ensure_model(file)?;
        }
        Ok(())
    }

    pub(crate) fn dictionary(&self) -> Result<String> {
        let path = self.ensure_model(&DICTIONARY)?;
        fs::read_to_string(&path).with_context(|| format!("reading dictionary {}", path.display()))
    }

    pub(crate) fn session<'slot>(
        &self,
        slot: &'slot mut Option<Session>,
        network: Network,
    ) -> Result<&'slot mut Session> {
        match slot {
            Some(session) => Ok(session),
            None => Ok(slot.insert(self.open_session(network)?)),
        }
    }

    fn open_session(&self, network: Network) -> Result<Session> {
        let (model, external_data) = match network {
            Network::TableDetection => (&TABLE_DETECTION[0], Some(&TABLE_DETECTION[1])),
            Network::TableStructure => (&TABLE_STRUCTURE[0], Some(&TABLE_STRUCTURE[1])),
            Network::TextDetection => (&TEXT_DETECTION, None),
            Network::TextRecognition(RecModel::Mobile) => (&TEXT_MOBILE, None),
            Network::TextRecognition(RecModel::Server) => (&TEXT_SERVER, None),
        };
        let path = self.ensure_model(model)?;
        if let Some(data) = external_data {
            self.ensure_model(data)?;
        }

        static RUNTIME: LazyLock<ort::Result<()>> = LazyLock::new(|| {
            ort::init()
                .with_name("pdf-structure")
                .with_telemetry(false)
                .commit()
                .map(|_| ())
        });
        if let Err(error) = &*RUNTIME {
            bail!("initializing ONNX Runtime: {error}");
        }
        // External data is resolved relative to the graph file by ONNX Runtime.
        Session::builder()?
            .commit_from_file(&path)
            .with_context(|| format!("opening ONNX model {}", path.display()))
    }

    fn ensure_model(&self, file: &ModelFile) -> Result<PathBuf> {
        let path = self.models.join(file.path);
        match check_file(&path, file) {
            ModelStatus::Valid => return Ok(path),
            ModelStatus::Missing => {}
            ModelStatus::Invalid(error) => {
                tracing::warn!(model = file.path, %error, "cached model failed verification");
            }
        }
        tracing::info!(model = file.path, bytes = file.bytes, "downloading model");
        if file.path == DICTIONARY.path {
            let mut source = self.download_with_mirror(DICT_PRIMARY, DICT_MIRROR)?;
            let mut dictionary = String::new();
            source
                .by_ref()
                .take(file.bytes + 2)
                .read_to_string(&mut dictionary)
                .context("reading the OCR dictionary")?;
            let normalized = normalize_dictionary(&dictionary);
            store_model(&path, normalized.as_bytes(), file)?;
        } else {
            let source = match env::var("HF_ENDPOINT") {
                Ok(endpoint) if !endpoint.is_empty() => self.download(&format!(
                    "{}/{}",
                    endpoint.trim_end_matches('/'),
                    file.hf_path
                ))?,
                _ => self.download_with_mirror(
                    &format!("{HF_PRIMARY}/{}", file.hf_path),
                    &format!("{HF_MIRROR}/{}", file.hf_path),
                )?,
            };
            store_model(&path, source, file)?;
        }
        Ok(path)
    }

    fn download(&self, url: &str) -> Result<ureq::BodyReader<'static>> {
        let response = self
            .agent
            .get(url)
            .call()
            .with_context(|| format!("downloading {url}"))?;
        ensure!(
            response.status().is_success(),
            "HTTP {} from {url}",
            response.status()
        );
        Ok(response.into_body().into_reader())
    }

    fn download_with_mirror(
        &self,
        primary: &str,
        mirror: &str,
    ) -> Result<ureq::BodyReader<'static>> {
        match self.download(primary) {
            Ok(response) => Ok(response),
            Err(error) => {
                tracing::warn!(%error, "primary source unavailable, trying mirror");
                self.download(mirror)
                    .with_context(|| format!("primary source failed: {error:#}"))
            }
        }
    }

    pub(crate) fn pdfium(&self) -> Result<Pdfium> {
        let filename = Pdfium::pdfium_platform_library_name();
        if let Some(path) = path_env("PDF_STRUCTURE_PDFIUM_PATH") {
            let path = if path.is_dir() {
                path.join(filename)
            } else {
                path
            };
            return bind_pdfium(&path);
        }
        if let Ok(executable) = env::current_exe().map(|path| path.canonicalize().unwrap_or(path))
            && let Some(dir) = executable.parent()
        {
            for path in [dir.join(&filename), dir.join("lib").join(&filename)] {
                if path.is_file() {
                    match bind_pdfium(&path) {
                        Ok(pdfium) => return Ok(pdfium),
                        Err(error) => tracing::debug!(%error, "bundled PDFium could not be loaded"),
                    }
                }
            }
        }
        if let Ok(bindings) = Pdfium::bind_to_system_library() {
            return Ok(Pdfium::new(bindings));
        }

        let cached = self.root.join("pdfium").join(filename);
        if !cached.is_file() {
            self.download_pdfium(&cached)?;
        }
        bind_pdfium(&cached)
    }

    fn download_pdfium(&self, destination: &Path) -> Result<()> {
        let (platform, member) = match (env::consts::OS, env::consts::ARCH) {
            ("macos", "aarch64") => ("mac-arm64", "lib/libpdfium.dylib"),
            ("macos", "x86_64") => ("mac-x64", "lib/libpdfium.dylib"),
            ("linux", "aarch64") => ("linux-arm64", "lib/libpdfium.so"),
            ("linux", "x86_64") => ("linux-x64", "lib/libpdfium.so"),
            ("windows", "x86_64") => ("win-x64", "bin/pdfium.dll"),
            (os, arch) => bail!(
                "automatic PDFium download is unavailable for {os}/{arch}; set PDF_STRUCTURE_PDFIUM_PATH"
            ),
        };
        tracing::info!(platform, "downloading PDFium");
        let source = self.download(&format!("{PDFIUM_RELEASE}/pdfium-{platform}.tgz"))?;
        let mut archive = tar::Archive::new(GzDecoder::new(source));
        for entry in archive.entries().context("reading the PDFium archive")? {
            let mut entry = entry.context("reading a PDFium archive entry")?;
            if entry.path()?.as_ref() == Path::new(member) && entry.header().entry_type().is_file()
            {
                return publish_file(destination, |output| {
                    io::copy(&mut entry, output).context("extracting the PDFium library")?;
                    Ok(())
                });
            }
        }
        bail!("the PDFium archive for {platform} did not contain {member}");
    }
}

fn path_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

fn bind_pdfium(path: &Path) -> Result<Pdfium> {
    let bindings = Pdfium::bind_to_library(path)
        .with_context(|| format!("loading PDFium from {}", path.display()))?;
    Ok(Pdfium::new(bindings))
}

fn check_file(path: &Path, spec: &ModelFile) -> ModelStatus {
    let input = match File::open(path) {
        Ok(input) => input,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return ModelStatus::Missing,
        Err(error) => return ModelStatus::Invalid(error.into()),
    };
    let result = (|| {
        let actual = input.metadata()?.len();
        ensure!(
            actual == spec.bytes,
            "expected {} bytes, found {actual}",
            spec.bytes
        );
        copy_verified(input, io::sink(), spec)
    })();
    match result {
        Ok(()) => ModelStatus::Valid,
        Err(error) => ModelStatus::Invalid(error),
    }
}

fn store_model(path: &Path, source: impl Read, spec: &ModelFile) -> Result<()> {
    publish_file(path, |destination| copy_verified(source, destination, spec))
        .with_context(|| format!("storing verified model {}", path.display()))
}

fn copy_verified(source: impl Read, mut destination: impl Write, spec: &ModelFile) -> Result<()> {
    let mut source = source.take(spec.bytes + 1);
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    let mut bytes = 0_u64;
    loop {
        let count = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        let chunk = &buffer[..count];
        destination.write_all(chunk)?;
        hash.update(chunk);
        bytes += count as u64;
    }
    ensure!(
        bytes == spec.bytes,
        "expected {} bytes, read {bytes}",
        spec.bytes
    );
    let actual = format!("{:x}", hash.finalize());
    ensure!(
        actual == spec.sha256,
        "expected SHA-256 {}, computed {actual}",
        spec.sha256
    );
    Ok(())
}

fn publish_file(destination: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let dir = destination
        .parent()
        .context("cache destination has no parent directory")?;
    let name = destination
        .file_name()
        .ok_or_else(|| anyhow!("cache destination has no filename"))?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // Concurrent downloads use separate staging directories on the destination filesystem.
    let stage = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(dir)?;
    let mut partial_name = name.to_os_string();
    partial_name.push(".part");
    let partial = stage.path().join(partial_name);
    let mut output = File::create(&partial)?;
    write(&mut output)?;
    drop(output);
    fs::rename(&partial, destination)
        .with_context(|| format!("publishing {}", destination.display()))?;
    Ok(())
}

fn normalize_dictionary(dictionary: &str) -> String {
    let mut result = String::with_capacity(dictionary.len());
    let dictionary = dictionary
        .strip_suffix("\r\n")
        .or_else(|| dictionary.strip_suffix('\n'))
        .unwrap_or(dictionary);
    for (index, line) in dictionary.split('\n').enumerate() {
        if index > 0 {
            result.push('\n');
        }
        let line = line.trim_end_matches('\r');
        result.push_str(if line == "'" { "''" } else { line });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{ModelFile, ModelStatus, check_file, normalize_dictionary, store_model};
    use std::fs;

    #[test]
    fn publishes_only_verified_downloads() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("example.onnx");
        let model = ModelFile {
            path: "example.onnx",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            hf_path: "unused",
        };
        assert!(store_model(&path, &b"ab"[..], &model).is_err());
        assert!(store_model(&path, &b"abd"[..], &model).is_err());
        assert!(matches!(check_file(&path, &model), ModelStatus::Missing));
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        store_model(&path, &b"abc"[..], &model)?;
        assert!(store_model(&path, &b"abcd"[..], &model).is_err());
        assert_eq!(fs::read(&path)?, b"abc");
        assert!(matches!(check_file(&path, &model), ModelStatus::Valid));
        Ok(())
    }

    #[test]
    fn normalizes_dictionary_line_endings_and_apostrophe_entry() {
        assert_eq!(normalize_dictionary("A\n'\n'h\n \n"), "A\n''\n'h\n ");
        assert_eq!(normalize_dictionary("一\n\n"), "一\n");
        assert_eq!(
            normalize_dictionary("A\r\n'\r\n'h\r\n \r\n\r\n"),
            "A\n''\n'h\n \n"
        );
    }
}
