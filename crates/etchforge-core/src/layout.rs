use crate::decimal;
use anyhow::Result;
use serde::Serialize;
use uuid::Uuid;

type Reader<'a> = dyn FnMut(u64, usize) -> Result<Vec<u8>> + 'a;

#[derive(Clone, Serialize)]
pub struct Partition {
    number: usize,
    pub kind: String,
    #[serde(serialize_with = "decimal")]
    pub start: u64,
    #[serde(serialize_with = "decimal")]
    pub size: u64,
    pub filesystem: String,
    pub label: String,
    pub bootable: bool,
}

#[derive(Clone, Serialize)]
pub struct Layout {
    pub scheme: String,
    pub sector: u64,
    pub issues: Vec<String>,
    pub partitions: Vec<Partition>,
}

fn u32at(data: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(data[i..i + 4].try_into().unwrap())
}
fn u64at(data: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(data[i..i + 8].try_into().unwrap())
}
fn text(data: &[u8]) -> String {
    String::from_utf8_lossy(data)
        .trim_matches(['\0', ' '])
        .into()
}

fn filesystem(read: &mut Reader, at: u64, len: u64) -> Result<(String, String)> {
    let b = read(at, 512)?;
    let (kind, label) = match &b[3..11] {
        b"NTFS    " => ("NTFS", String::new()),
        b"EXFAT   " => ("exFAT", String::new()),
        b"-FVE-FS-" => ("BitLocker", String::new()),
        _ if &b[..4] == b"XFSB" => ("XFS", String::new()),
        _ if &b[32..36] == b"NXSB" => ("APFS", String::new()),
        _ if &b[82..87] == b"FAT32" => ("FAT32", text(&b[71..82])),
        _ if &b[54..57] == b"FAT" => ("FAT12/16", text(&b[43..54])),
        _ if &b[..6] == b"LUKS\xba\xbe" => ("LUKS", String::new()),
        _ if len >= 2048 => {
            let sb = read(at + 1024, 1024)?;
            if sb[56..58] == [0x53, 0xef] {
                let fs = if u32at(&sb, 96) & 0x40 != 0 {
                    "ext4"
                } else if u32at(&sb, 92) & 4 != 0 {
                    "ext3"
                } else {
                    "ext2"
                };
                (fs, text(&sb[120..136]))
            } else if &sb[..2] == b"H+" {
                ("HFS+", String::new())
            } else {
                ("—", String::new())
            }
        }
        _ => ("—", String::new()),
    };
    Ok((kind.into(), label))
}

impl Layout {
    fn push(&mut self, read: &mut Reader, mut p: Partition) -> Result<()> {
        let (fs, label) = filesystem(read, p.start, p.size)?;
        p.filesystem = fs;
        if p.label.is_empty() {
            p.label = label;
        }
        self.partitions.push(p);
        Ok(())
    }

    fn mbr(&mut self, read: &mut Reader, sectors: u64, mbr: &[u8]) -> Result<()> {
        for (i, e) in mbr[446..510].as_chunks::<16>().0.iter().enumerate() {
            let kind = e[4];
            if kind == 0xee {
                self.issues.push("Protective MBR without GPT header".into());
            }
            let start = u32at(e, 8) as u64;
            let n = u32at(e, 12) as u64;
            if kind == 0 || n == 0 {
                continue;
            }
            if start == 0 || start + n > sectors {
                self.issues
                    .push(format!("Partition {} outside disk", i + 1));
                continue;
            }
            if matches!(kind, 5 | 15 | 0x85) {
                self.partitions.push(Partition {
                    number: i + 1,
                    kind: "Extended".into(),
                    start: start * 512,
                    size: n * 512,
                    filesystem: "—".into(),
                    label: String::new(),
                    bootable: false,
                });
                self.extended(read, start, start + n)?;
            } else {
                self.push(
                    read,
                    Partition {
                        number: i + 1,
                        kind: format!("MBR 0x{kind:02X}"),
                        start: start * 512,
                        size: n * 512,
                        filesystem: String::new(),
                        label: String::new(),
                        bootable: e[0] == 0x80,
                    },
                )?;
            }
        }
        if !self.partitions.is_empty() {
            self.scheme = "MBR".into();
        }
        Ok(())
    }

    fn extended(&mut self, read: &mut Reader, base: u64, end: u64) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let mut at = base;
        for i in 5..133 {
            if at >= end || !seen.insert(at) {
                break;
            }
            let b = read(at * 512, 512)?;
            if b[510..] != [0x55, 0xaa] {
                break;
            }
            let start = at + u32at(&b, 454) as u64;
            let n = u32at(&b, 458) as u64;
            if b[450] != 0 && n != 0 {
                if start <= at || start + n > end {
                    break;
                }
                self.push(
                    read,
                    Partition {
                        number: i,
                        kind: format!("MBR 0x{:02X}", b[450]),
                        start: start * 512,
                        size: n * 512,
                        filesystem: String::new(),
                        label: String::new(),
                        bootable: b[446] == 0x80,
                    },
                )?;
            }
            let next = u32at(&b, 470) as u64;
            if b[466] == 0 || next == 0 {
                return Ok(());
            }
            at = base + next;
        }
        self.issues.push("Invalid or cyclic EBR chain".into());
        Ok(())
    }

    fn gpt(&mut self, read: &mut Reader, size: u64, h: &[u8]) -> Result<()> {
        let s = self.sector;
        let sectors = size / s;
        let valid_crc = |b: &[u8]| {
            let n = u32at(b, 12) as usize;
            if !(92..=b.len()).contains(&n) {
                return false;
            }
            let mut header = b[..n].to_vec();
            header[16..20].fill(0);
            crc32fast::hash(&header) == u32at(b, 16)
        };
        if !valid_crc(h) || u64at(h, 24) != 1 {
            self.issues
                .push("Primary GPT header CRC or position invalid".into());
        }
        let count = u32at(h, 80) as u64;
        let width = u32at(h, 84) as u64;
        let first = u64at(h, 40);
        let last = u64at(h, 48);
        let lba = u64at(h, 72);
        if !(1..=16384).contains(&count)
            || !(128..=1024).contains(&width)
            || lba < 2
            || lba >= sectors
            || count * width > size - lba * s
            || first > last
            || last >= sectors
        {
            self.issues.push("Invalid GPT table bounds".into());
            return Ok(());
        }
        let len = (count * width) as usize;
        let entries = read(lba * s, len)?;
        if crc32fast::hash(&entries) != u32at(h, 88) {
            self.issues.push("GPT entry CRC mismatch".into());
        }
        let backup = u64at(h, 32);
        if backup >= sectors || backup <= last {
            self.issues.push("Invalid backup GPT location".into());
        } else {
            let b = read(backup * s, s as usize)?;
            let backup_lba = u64at(&b, 72);
            if &b[..8] != b"EFI PART"
                || !valid_crc(&b)
                || u64at(&b, 24) != backup
                || u64at(&b, 32) != 1
                || b[40..72] != h[40..72]
                || b[80..92] != h[80..92]
            {
                self.issues
                    .push("Backup GPT header CRC or metadata mismatch".into());
            }
            if backup_lba <= last
                || backup_lba >= backup
                || count * width > (backup - backup_lba) * s
                || read(backup_lba * s, len)? != entries
            {
                self.issues.push("Backup GPT entries mismatch".into());
            }
        }
        for (i, e) in entries.chunks_exact(width as usize).enumerate() {
            let id = Uuid::from_bytes_le(e[..16].try_into().unwrap());
            if id.is_nil() {
                continue;
            }
            let (a, b) = (u64at(e, 32), u64at(e, 40));
            if a < first || b > last || a > b {
                self.issues
                    .push(format!("Partition {} outside GPT usable range", i + 1));
                continue;
            }
            let kind = match id.to_string().as_str() {
                "c12a7328-f81f-11d2-ba4b-00a0c93ec93b" => "EFI System".into(),
                "0fc63daf-8483-4772-8e79-3d69d8477de4" => "Linux".into(),
                "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" => "Microsoft Basic Data".into(),
                other => other.to_owned(),
            };
            let label = char::decode_utf16(
                e[56..128]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .take_while(|&n| n != 0),
            )
            .map(|c| c.unwrap_or('�'))
            .collect();
            self.push(
                read,
                Partition {
                    number: i + 1,
                    start: a * s,
                    size: (b - a + 1) * s,
                    filesystem: String::new(),
                    label,
                    bootable: kind == "EFI System",
                    kind,
                },
            )?;
        }
        Ok(())
    }
}

pub fn inspect(
    size: u64,
    optical: bool,
    mut read: impl FnMut(u64, usize) -> Result<Vec<u8>>,
) -> Result<Layout> {
    let mut l = Layout {
        scheme: "—".into(),
        sector: 512,
        issues: vec![],
        partitions: vec![],
    };
    if optical {
        let b = read(16 * 2048, 2048)?;
        let iso = &b[1..6] == b"CD001";
        l.scheme = if iso { "ISO 9660" } else { "UDF" }.into();
        l.sector = 2048;
        l.partitions.push(Partition {
            number: 1,
            kind: "Optical".into(),
            start: 0,
            size,
            filesystem: l.scheme.clone(),
            label: if iso { text(&b[40..72]) } else { String::new() },
            bootable: false,
        });
        return Ok(l);
    }
    let mbr = read(0, 512)?;
    let signature = mbr[510..] == [0x55, 0xaa];
    for s in [512, 4096] {
        if size < 3 * s {
            continue;
        }
        let h = read(s, s as usize)?;
        if &h[..8] == b"EFI PART" {
            l.scheme = "GPT".into();
            l.sector = s;
            if !signature
                || !mbr[446..510]
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .any(|e| e[4] == 0xee)
            {
                l.issues.push("Missing protective MBR".into());
            }
            l.gpt(&mut read, size, &h)?;
            break;
        }
    }
    if l.scheme != "GPT" {
        if signature {
            l.mbr(&mut read, size / 512, &mbr)?;
        }
        if l.partitions.is_empty() {
            let (filesystem, label) = filesystem(&mut read, 0, size)?;
            if filesystem != "—" {
                l.partitions.push(Partition {
                    number: 1,
                    kind: "Volume".into(),
                    start: 0,
                    size,
                    filesystem,
                    label,
                    bootable: false,
                });
            }
        }
    }
    let mut ranges: Vec<_> = l
        .partitions
        .iter()
        .filter(|p| p.kind != "Extended")
        .collect();
    ranges.sort_by_key(|p| p.start);
    for pair in ranges.windows(2) {
        if pair[0].start + pair[0].size > pair[1].start {
            l.issues
                .push(format!("Overlap: {} / {}", pair[0].number, pair[1].number));
        }
    }
    Ok(l)
}
