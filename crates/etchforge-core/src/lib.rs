mod convert;
mod layout;
mod qemu;

pub use convert::{convert, formats, Output};
pub use layout::{Layout, Partition};
pub use qemu::Qemu;

use anyhow::{ensure, Context, Result};
use md5::Md5;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

pub struct Job<'a> {
    pub cancel: &'a AtomicBool,
    pub progress: &'a dyn Fn(u8),
}

impl Job<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "cancelled");
        Ok(())
    }
}

fn decimal<S: serde::Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&n.to_string())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    pub path: PathBuf,
    pub name: String,
    pub format: String,
    #[serde(serialize_with = "decimal")]
    pub bytes: u64,
    #[serde(serialize_with = "decimal")]
    pub virtual_bytes: u64,
    pub allocated: Option<String>,
    pub sha256: String,
    pub md5: String,
    pub layout: Layout,
    pub backing: Option<String>,
    pub details: Option<String>,
    #[serde(skip)]
    modified: SystemTime,
}

impl Image {
    fn check_source(&self) -> Result<()> {
        let meta = self.path.metadata()?;
        ensure!(
            meta.len() == self.bytes && meta.modified()? == self.modified,
            "Source changed. Import it again."
        );
        Ok(())
    }
}

fn read_at(f: &mut File, offset: u64, size: usize) -> Result<Vec<u8>> {
    let mut data = vec![0; size];
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut data)?;
    Ok(data)
}

fn fixed_vhd(f: &mut File, len: u64) -> Result<bool> {
    if len < 1024 {
        return Ok(false);
    }
    let mut tail = read_at(f, len - 512, 512)?;
    if !tail.starts_with(b"conectix") {
        return Ok(false);
    }
    let be32 = |pos| u32::from_be_bytes(tail[pos..pos + 4].try_into().unwrap());
    let kind = be32(60);
    let stored = be32(64);
    if kind != 2 {
        return Ok(false);
    }
    tail[64..68].fill(0);
    let actual = !tail.iter().map(|&b| u32::from(b)).sum::<u32>();
    ensure!(actual == stored, "Invalid fixed VHD footer checksum");
    Ok(true)
}

pub fn inspect(path: &Path, qemu: Option<&Qemu>, job: &Job) -> Result<Image> {
    job.check()?;
    let path = std::path::absolute(path)?;
    let meta = fs::metadata(&path)?;
    let len = meta.len();
    ensure!(meta.is_file() && len > 0, "Select a non-empty image file");
    let mut f = File::open(&path)?;
    let mut optical = false;
    for sector in 16..32 {
        if (sector + 1) * 2048 > len {
            break;
        }
        let sig = read_at(&mut f, sector * 2048 + 1, 5)?;
        if matches!(&sig[..], b"CD001" | b"NSR02" | b"NSR03") {
            optical = true;
            break;
        }
    }
    let mut format = "raw".to_owned();
    let mut size = len;
    let mut backing = None;
    let mut details = None;
    let mut allocated = None;
    if optical {
        format = "iso".into();
    } else if let Some(q) = qemu {
        let fixed = fixed_vhd(&mut f, len)?;
        let info = q.info(&path, fixed.then_some("vpc"), job)?;
        format = info["format"].as_str().context("No format")?.into();
        ensure!(
            matches!(
                &*format,
                "raw" | "vmdk" | "vdi" | "vhdx" | "vpc" | "qcow2" | "dmg"
            ),
            "Unsupported format: {format}"
        );
        size = info["virtual-size"].as_u64().context("No virtual size")?;
        if fixed {
            ensure!(
                format == "vpc" && size == len - 512,
                "Inconsistent fixed VHD capacity"
            );
        }
        allocated = info["actual-size"].as_u64().map(|n| n.to_string());
        backing = info["backing-filename"].as_str().map(String::from);
        if !info["format-specific"].is_null() || info["snapshots"].is_array() {
            details = Some(format!(
                "Snapshots: {}\n{}",
                info["snapshots"].as_array().map_or(0, Vec::len),
                serde_json::to_string_pretty(&info["format-specific"])?
            ));
        }
    } else {
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let head = read_at(&mut f, 0, len.min(1024) as usize)?;
        let tail = read_at(&mut f, len.saturating_sub(512), len.min(512) as usize)?;
        let container = [
            b"QFI\xfb".as_slice(),
            b"vhdxfile",
            b"KDMV",
            b"# Disk DescriptorFile",
        ]
        .iter()
        .any(|sig| head.starts_with(sig))
            || head.get(64..68) == Some(b"\x7f\x10\xda\xbe")
            || tail.starts_with(b"conectix")
            || tail.starts_with(b"koly");
        ensure!(
            !container && matches!(&*ext, "raw" | "img" | "dd" | "ima" | "bin"),
            "qemu-img required for container images"
        );
    }
    // qemu-img reports a sector-rounded virtual size even for truncated raw files.
    ensure!(
        format != "raw" || (len == size && len % 512 == 0),
        "RAW length must be a multiple of 512 bytes"
    );
    ensure!(
        size > 0 && (optical || size % 512 == 0),
        "Virtual size must be a multiple of 512 bytes"
    );
    #[cfg(unix)]
    if allocated.is_none() {
        use std::os::unix::fs::MetadataExt;
        allocated = Some((meta.blocks() * 512).to_string());
    }
    let layout = layout::inspect(size, optical, |offset, count| {
        job.check()?;
        ensure!(
            offset <= size && count as u64 <= size - offset,
            "Read outside image"
        );
        match format.as_str() {
            "raw" | "iso" => read_at(&mut f, offset, count),
            _ => qemu
                .context("qemu-img missing")?
                .read(&path, &format, offset, count, job),
        }
    })?;
    f.rewind()?;
    let mut sha = Sha256::new();
    let mut md = Md5::new();
    stream(&mut f, len, job, |chunk| {
        sha.update(chunk);
        md.update(chunk);
        Ok(())
    })?;
    let image = Image {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path,
        format,
        bytes: len,
        virtual_bytes: size,
        allocated,
        backing,
        details,
        sha256: format!("{:x}", sha.finalize()),
        md5: format!("{:x}", md.finalize()),
        layout,
        modified: meta.modified()?,
    };
    image.check_source()?;
    job.check()?;
    (job.progress)(100);
    Ok(image)
}

fn stream(
    file: &mut File,
    len: u64,
    job: &Job,
    mut consume: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut buf = vec![0; 4 * 1024 * 1024];
    let (mut done, mut last) = (0u64, 0);
    loop {
        job.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        consume(&buf[..n])?;
        done += n as u64;
        let pct = ((done as f64 / len as f64) * 98.) as u8;
        if pct > last {
            (job.progress)(pct);
            last = pct;
        }
    }
    ensure!(done == len, "Source size changed");
    Ok(())
}
