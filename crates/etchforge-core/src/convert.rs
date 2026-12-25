use crate::{stream, Image, Job, Qemu};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::{Builder, TempPath};

#[derive(Serialize)]
pub struct Format {
    id: &'static str,
    name: &'static str,
    extension: &'static str,
    #[serde(skip)]
    driver: &'static str,
    #[serde(skip)]
    options: Option<&'static str>,
}
pub fn formats() -> [Format; 10] {
    [
        ("esxi", "ESXi flat VMDK", "vmdk", "raw", None),
        (
            "vhd",
            "VHD · Fixed",
            "vhd",
            "vpc",
            Some("subformat=fixed,force_size=on"),
        ),
        (
            "vhdx",
            "VHDX · Dynamic",
            "vhdx",
            "vhdx",
            Some("subformat=dynamic"),
        ),
        ("qcow2", "QCOW2", "qcow2", "qcow2", None),
        ("vdi", "VDI", "vdi", "vdi", None),
        ("raw", "RAW", "raw", "raw", None),
        (
            "vmdk-sparse",
            "VMDK · monolithicSparse",
            "vmdk",
            "vmdk",
            Some("subformat=monolithicSparse"),
        ),
        (
            "vmdk-flat",
            "VMDK · monolithicFlat",
            "vmdk",
            "vmdk",
            Some("subformat=monolithicFlat"),
        ),
        (
            "vmdk-split",
            "VMDK · twoGbMaxExtentSparse",
            "vmdk",
            "vmdk",
            Some("subformat=twoGbMaxExtentSparse"),
        ),
        (
            "vmdk-stream",
            "VMDK · streamOptimized",
            "vmdk",
            "vmdk",
            Some("subformat=streamOptimized"),
        ),
    ]
    .map(|(id, name, extension, driver, options)| Format {
        id,
        name,
        extension,
        driver,
        options,
    })
}

#[derive(Serialize)]
pub struct Output {
    pub files: Vec<PathBuf>,
    pub bytes: String,
}

pub fn convert(
    image: &Image,
    id: &str,
    folder: &Path,
    qemu: Option<&Qemu>,
    job: &Job,
) -> Result<Output> {
    job.check()?;
    image.check_source()?;
    ensure!(image.format != "iso", "Optical images cannot be converted");
    let fmt = formats()
        .into_iter()
        .find(|f| f.id == id)
        .context("Unknown format")?;
    let stem = image
        .path
        .file_stem()
        .context("No filename")?
        .to_string_lossy();
    let base = format!("{stem}-{id}");
    if fmt.extension == "vmdk" {
        ensure!(
            !base.contains(['"', '\\', '\n', '\r']),
            "Invalid VMDK filename"
        );
    }
    let name = format!("{base}.{}", fmt.extension);
    let folder = std::path::absolute(folder)?;
    fs::create_dir_all(&folder)?;
    ensure!(
        !folder.join(&name).try_exists()?,
        "File already exists: {name}"
    );
    let temp = Builder::new().prefix(".etchforge-").tempdir_in(&folder)?;
    let primary = temp.path().join(&name);
    let flat_name = format!("{base}-flat.vmdk");
    let data = if id == "esxi" {
        temp.path().join(&flat_name)
    } else {
        primary.clone()
    };
    if id == "esxi" && image.format == "raw" {
        let mut src = File::open(&image.path)?;
        let mut dst = File::create_new(&data)?;
        let mut hash = Sha256::new();
        stream(&mut src, image.bytes, job, |chunk| {
            dst.write_all(chunk)?;
            hash.update(chunk);
            Ok(())
        })?;
        dst.sync_all()?;
        ensure!(
            format!("{:x}", hash.finalize()) == image.sha256,
            "Source checksum changed"
        );
    } else {
        let q = qemu.context("qemu-img required")?;
        q.convert(
            &image.path,
            &image.format,
            &data,
            fmt.driver,
            fmt.options,
            job,
        )?;
        let info = q.info(&data, Some(fmt.driver), job)?;
        ensure!(
            info["virtual-size"].as_u64() == Some(image.virtual_bytes),
            "Virtual capacity changed during conversion"
        );
    }
    if id == "esxi" {
        ensure!(
            data.metadata()?.len() == image.virtual_bytes,
            "Flat disk length mismatch"
        );
        let sectors = image.virtual_bytes / 512;
        let cid = uuid::Uuid::new_v4().as_fields().0;
        let cylinders = (sectors / (255 * 63)).max(1);
        fs::write(
            &primary,
            format!(
                r#"# Disk DescriptorFile
version=1
encoding="UTF-8"
CID={cid:08x}
parentCID=ffffffff
createType="vmfs"

# Extent description
RW {sectors} VMFS "{flat_name}"

# The Disk Data Base
#DDB
ddb.adapterType = "lsilogic"
ddb.geometry.cylinders = "{cylinders}"
ddb.geometry.heads = "255"
ddb.geometry.sectors = "63"
"#
            ),
        )?;
    }
    image.check_source()?;
    ensure!(primary.is_file(), "Missing output");
    let mut paths = Vec::new();
    let mut total = 0;
    for file in fs::read_dir(temp.path())? {
        let file = file?;
        ensure!(file.file_type()?.is_file(), "Unexpected output");
        let target = folder.join(file.file_name());
        ensure!(
            !target.try_exists()?,
            "File already exists: {}",
            target.display()
        );
        total += file.metadata()?.len();
        paths.push((file.path(), target));
    }
    paths.sort_by_key(|(p, _)| *p == primary);
    // Publish extents first. The exclusive move also protects against a competing writer
    // creating the target after the preflight above.
    let mut files = Vec::new();
    for (src, dst) in paths {
        let result = job.check().and_then(|_| {
            TempPath::try_from_path(src)?
                .persist_noclobber(&dst)
                .map_err(|e| e.error)?;
            Ok(())
        });
        if let Err(err) = result {
            for path in &files {
                let _ = fs::remove_file(path);
            }
            return Err(err);
        }
        files.push(dst);
    }
    (job.progress)(100);
    Ok(Output {
        files,
        bytes: total.to_string(),
    })
}
