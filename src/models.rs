//! Downloads the AI models the first time they are needed.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::engine::Report;
use crate::language::{tr, tr_with};

const MEGABYTE: usize = 1024 * 1024;

/// A model file and where to find it.
pub struct Model {
    file_name: &'static str,
    url: &'static str,
    sha256: &'static str,
}

/// Separates people, characters and objects from the background.
/// Made by Prama LLC; converted to ONNX by the rembg project.
pub const BEN3: Model = Model {
    file_name: "ben3.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/ben3.onnx",
    sha256: "798ff57f5cd8eef08eb8475f663369644ace44af14e2f3f261146e2322379af2",
};

/// The same task, with more attention to fine details. By Peng Zheng et al.
///
/// The original has operations that Vulkan lacks. This version does the same
/// calculations in a way that runs entirely on the graphics card.
pub const BIREFNET: Model = Model {
    file_name: "birefnet-general-vulkan.onnx",
    url: "https://github.com/Arkhrer/StickArk/releases/download/models-1/birefnet-general-vulkan.onnx",
    sha256: "24f8fd618c64452420e0ef73df605da9047e5e3ba69b8df97adbb7dae4cba8bc",
};

/// The same task, trained only with anime. By SkyTNT.
pub const ISNET: Model = Model {
    file_name: "isnet-anime.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-anime.onnx",
    sha256: "f15622d853e8260172812b657053460e20806f04b9e05147d49af7bed31a6e99",
};

/// Removes noise and JPEG artifacts. By Kai Zhang et al.
pub const SCUNET: Model = Model {
    file_name: "scunet-color-real-psnr.onnx",
    url: "https://github.com/Arkhrer/StickArk/releases/download/models-1/scunet-color-real-psnr.onnx",
    sha256: "9a671d72f54d85afe5688169777f371e0ca609b9c9c669a767073581e3b37891",
};

/// Makes an image four times larger. By Xintao Wang et al.
pub const REAL_ESRGAN: Model = Model {
    file_name: "realesr-general-x4v3.onnx",
    url: "https://github.com/Arkhrer/StickArk/releases/download/models-1/realesr-general-x4v3.onnx",
    sha256: "a7ab0d74f1cb8dbc3db8d7a8255d9411a95194b22ef93af3f4e6c49fcf94eed9",
};

impl Model {
    /// Where the model is on disk, after downloading it if needed.
    pub fn path(&self, report: &Report) -> Result<PathBuf> {
        let folder = dirs::data_dir()
            .context(tr("could not find the folder for user data"))?
            .join("stickark/models");
        let path = folder.join(self.file_name);
        if !path.exists() {
            fs::create_dir_all(&folder)?;
            self.download(&path, report)
                .with_context(|| tr_with("could not download {}", &[&self.url]))?;
        }
        Ok(path)
    }

    fn download(&self, destination: &Path, report: &Report) -> Result<()> {
        // an interrupted download must never look like a finished one
        let partial = destination.with_extension("part");
        let mut body = web_client().get(self.url).call()?.into_body();
        let size = body.content_length().unwrap_or(0) as usize / MEGABYTE;

        let file = File::create(&partial)?;
        let task = tr_with("Downloading {}, only once (MB)", &[&self.file_name]);
        let hash = copy_with_hash(body.as_reader(), file, |copied| {
            report(&task, copied / MEGABYTE, size)
        })?;

        if hash != self.sha256 {
            fs::remove_file(&partial)?;
        }
        ensure!(
            hash == self.sha256,
            tr("the file arrived damaged; try again")
        );
        fs::rename(&partial, destination)?;
        Ok(())
    }
}

/// Trusts the same certificates as the rest of the system, which matters on
/// networks that use their own.
fn web_client() -> Agent {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::new_with_config(Agent::config_builder().tls_config(tls).build())
}

/// Copies everything and returns the SHA-256 of what went through.
fn copy_with_hash(
    mut source: impl Read,
    mut destination: impl Write,
    progress: impl Fn(usize) -> Result<()>,
) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; MEGABYTE];
    let mut copied = 0;
    loop {
        let length = source.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        let chunk = &buffer[..length];
        hasher.update(chunk);
        destination.write_all(chunk)?;
        copied += length;
        progress(copied)?;
    }
    destination.flush()?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_and_hashes() {
        let mut copy = Vec::new();
        let hash = copy_with_hash("abc".as_bytes(), &mut copy, |_| Ok(())).unwrap();

        assert_eq!(copy, b"abc");
        // the reference value from the SHA-256 standard
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
