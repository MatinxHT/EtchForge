use etchforge_core::{convert, formats, inspect, Job, Qemu};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::tempdir;

fn gpt(s: usize) -> Vec<u8> {
    let n = 4096;
    let mut bytes = vec![0; n * s];
    bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
    bytes[450] = 0xee;
    bytes[454] = 1;
    bytes[458..462].copy_from_slice(&4095u32.to_le_bytes());
    let mut table = vec![0; 128 * 128];
    table[..16].copy_from_slice(
        &uuid::Uuid::parse_str("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
            .unwrap()
            .to_bytes_le(),
    );
    table[16..32].copy_from_slice(&[1; 16]);
    table[32..40].copy_from_slice(&2048u64.to_le_bytes());
    table[40..48].copy_from_slice(&3071u64.to_le_bytes());
    for (lba, other, entries) in [(1, n - 1, 2), (n - 1, 1, n - 1 - table.len() / s)] {
        bytes[entries * s..entries * s + table.len()].copy_from_slice(&table);
        let header = &mut bytes[lba * s..lba * s + 92];
        header[..8].copy_from_slice(b"EFI PART");
        header[10] = 1;
        header[12] = 92;
        for (pos, v) in [(24, lba), (32, other), (40, 34), (48, 4062), (72, entries)] {
            header[pos..pos + 8].copy_from_slice(&(v as u64).to_le_bytes());
        }
        header[56..72].copy_from_slice(&[2; 16]);
        header[80] = 128;
        header[84] = 128;
        header[88..92].copy_from_slice(&crc32fast::hash(&table).to_le_bytes());
        let crc = crc32fast::hash(header);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
    }
    bytes[2048 * s + 82..2048 * s + 87].copy_from_slice(b"FAT32");
    bytes
}

const JOB: Job<'static> = Job {
    cancel: &CANCEL,
    progress: &|_| {},
};
static CANCEL: AtomicBool = AtomicBool::new(false);

#[test]
fn raw_gpt_crc_and_4k() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("disk.raw");
    for size in [512, 4096] {
        let mut bytes = gpt(size);
        fs::write(&path, &bytes).unwrap();
        let image = inspect(&path, None, &JOB).unwrap();
        assert_eq!(image.layout.sector, size as u64);
        assert_eq!(image.layout.partitions[0].filesystem, "FAT32");
        assert!(image.layout.issues.is_empty());
        bytes[size + 16] ^= 1;
        bytes[4095 * size + 16] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert_eq!(inspect(&path, None, &JOB).unwrap().layout.issues.len(), 2);
    }
}

#[test]
fn esxi_cancel_collision_and_source_change() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("tiny.img");
    let mut data = vec![0; 1024 * 1024];
    data[510..512].copy_from_slice(&[0x55, 0xaa]);
    data[446] = 0x80;
    data[450] = 0x83;
    data[454] = 1;
    data[458] = 128;
    fs::write(&src, &data).unwrap();
    let image = inspect(&src, None, &JOB).unwrap();
    assert_eq!(image.layout.scheme, "MBR");
    assert!(image.layout.partitions[0].bootable);
    let cancel = AtomicBool::new(false);
    let job = Job {
        cancel: &cancel,
        progress: &|_| cancel.store(true, Ordering::Relaxed),
    };
    assert!(convert(&image, "esxi", dir.path(), None, &job).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    let flat = dir.path().join("tiny-esxi-flat.vmdk");
    fs::write(&flat, b"keep").unwrap();
    assert!(convert(&image, "esxi", dir.path(), None, &JOB).is_err());
    assert_eq!(fs::read(&flat).unwrap(), b"keep");
    fs::remove_file(flat).unwrap();
    let result = convert(&image, "esxi", dir.path(), None, &JOB).unwrap();
    assert_eq!(fs::read(&result.files[0]).unwrap(), data);
    assert!(fs::read_to_string(&result.files[1])
        .unwrap()
        .contains("RW 2048 VMFS \"tiny-esxi-flat.vmdk\""));
    fs::write(&src, b"changed").unwrap();
    assert!(convert(&image, "esxi", &dir.path().join("new"), None, &JOB).is_err());
}

#[test]
fn optical_and_bad_inputs() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("cd.iso");
    let mut b = vec![0; 64 * 1024];
    b[32769..32774].copy_from_slice(b"CD001");
    fs::write(&src, b).unwrap();
    let image = inspect(&src, None, &JOB).unwrap();
    assert_eq!(image.format, "iso");
    assert!(convert(&image, "esxi", dir.path(), None, &JOB).is_err());
    let bad = dir.path().join("bad.raw");
    fs::write(&bad, [1; 513]).unwrap();
    assert!(inspect(&bad, None, &JOB).is_err());
    fs::write(&bad, [0; 512]).unwrap();
    let zero = inspect(&bad, None, &JOB).unwrap();
    assert_eq!(
        zero.sha256,
        "076a27c79e5ace2a3d47f9dd2e83e4ff6ea8872b3c2218f66c92b89b55f36560"
    );
    assert_eq!(zero.md5, "bf619eac0cdf3f68d496ea9344137e8b");
}

fn real_qemu() -> Qemu {
    let program = std::env::var_os("QEMU_IMG_PATH").unwrap_or_else(|| "qemu-img".into());
    Qemu::new(
        PathBuf::from(program),
        std::env::var_os("QEMU_LIB_DIR").map(PathBuf::from),
    )
}

#[test]
#[ignore = "uses real qemu-img; run with --include-ignored"]
fn real_qemu_roundtrip() {
    let q = real_qemu();
    println!("{}", q.version().unwrap());
    let dir = tempdir().unwrap();
    let path = dir.path().join("测试 image.raw");
    fs::write(&path, gpt(512)).unwrap();
    let src = inspect(&path, Some(&q), &JOB).unwrap();
    for fmt in formats() {
        let id = serde_json::to_value(fmt).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        println!("Testing {id}");
        let output = convert(&src, &id, dir.path(), Some(&q), &JOB).unwrap();
        let info = inspect(output.files.last().unwrap(), Some(&q), &JOB).unwrap();
        assert_eq!(info.virtual_bytes, src.bytes);
        if id == "vhd" {
            assert_eq!(info.format, "vpc");
        }
        assert_eq!(info.layout.scheme, "GPT");
        assert!(info.layout.issues.is_empty(), "{:?}", info.layout.issues);
        assert_eq!(info.layout.partitions[0].filesystem, "FAT32");
        let restored = convert(&info, "esxi", &dir.path().join(&id), Some(&q), &JOB).unwrap();
        assert_eq!(fs::read(&restored.files[0]).unwrap(), gpt(512));
    }
}

#[test]
#[ignore = "uses real qemu-img"]
fn fixed_vhd_and_qcow2_16mib_4k() {
    let q = real_qemu();
    let dir = tempdir().unwrap();
    let path = dir.path().join("4096.raw");
    let bytes = gpt(4096);
    fs::write(&path, &bytes).unwrap();
    let src = inspect(&path, Some(&q), &JOB).unwrap();
    for kind in ["vhd", "qcow2"] {
        let files = convert(&src, kind, dir.path(), Some(&q), &JOB)
            .unwrap()
            .files;
        let info = inspect(&files[0], Some(&q), &JOB).unwrap();
        assert_eq!(info.virtual_bytes, 16 * 1024 * 1024);
        assert_eq!(info.layout.sector, 4096);
        assert!(info.layout.issues.is_empty(), "{:?}", info.layout.issues);
        assert_eq!(info.layout.partitions[0].filesystem, "FAT32");
        if kind == "vhd" {
            assert_eq!(info.format, "vpc");
            let mut disk = fs::read(&files[0]).unwrap();
            assert_eq!(disk.len(), bytes.len() + 512);
            assert_eq!(&disk[..bytes.len()], bytes.as_slice());
            disk[bytes.len() + 64] ^= 1;
            fs::write(&files[0], disk).unwrap();
            assert!(inspect(&files[0], Some(&q), &JOB)
                .err()
                .unwrap()
                .to_string()
                .contains("checksum"));
        }
    }
}

#[test]
#[ignore = "uses real qemu-img"]
fn qemu_cancel_does_not_publish() {
    let q = real_qemu();
    let dir = tempdir().unwrap();
    let path = dir.path().join("cancel.raw");
    fs::write(&path, gpt(512)).unwrap();
    let src = inspect(&path, Some(&q), &JOB).unwrap();
    let cancel = AtomicBool::new(false);
    let job = Job {
        cancel: &cancel,
        progress: &|pct| {
            if pct < 100 {
                cancel.store(true, Ordering::Relaxed)
            }
        },
    };
    let result = convert(&src, "qcow2", dir.path(), Some(&q), &job);
    assert_eq!(result.err().unwrap().to_string(), "cancelled");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "uses real qemu-img"]
fn reject_sector_rounded_raw() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("partial.raw");
    fs::write(&path, [0; 513]).unwrap();
    let error = inspect(&path, Some(&real_qemu()), &JOB).err().unwrap();
    assert!(error.to_string().contains("RAW length"));
}
