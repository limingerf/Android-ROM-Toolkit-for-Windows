use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageFormat {
    Ext4,
    Erofs,
    F2fs,
    AndroidSparse,
    PayloadBin,
    BrotliDat,
    ZipRom,
    BootImg,
    VendorBoot,
    Vbmeta,
    SuperImg,
    DatTransfer,
    WinArchive,
    Unknown,
}

impl ImageFormat {
    pub fn label(&self) -> &'static str {
        match self {
            ImageFormat::Ext4 => "EXT4",
            ImageFormat::Erofs => "EROFS",
            ImageFormat::F2fs => "F2FS",
            ImageFormat::AndroidSparse => "SPARSE",
            ImageFormat::PayloadBin => "PAYLOAD",
            ImageFormat::BrotliDat => "DAT.BR",
            ImageFormat::ZipRom => "ZIP",
            ImageFormat::BootImg => "BOOT",
            ImageFormat::VendorBoot => "VENDOR_BOOT",
            ImageFormat::Vbmeta => "VBMETA",
            ImageFormat::SuperImg => "SUPER",
            ImageFormat::DatTransfer => "NEW.DAT",
            ImageFormat::WinArchive => "WIN",
            ImageFormat::Unknown => "RAW",
        }
    }
}

pub fn detect_format(path: &Path) -> ImageFormat {
    let lower_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if lower_name.ends_with(".new.dat.br") || lower_name.ends_with(".br") {
        return ImageFormat::BrotliDat;
    }
    if lower_name.ends_with(".new.dat") {
        return ImageFormat::DatTransfer;
    }
    if lower_name.ends_with(".win") || lower_name.contains(".win0") {
        return ImageFormat::WinArchive;
    }

    let Ok(mut file) = File::open(path) else {
        return ImageFormat::Unknown;
    };

    let mut head = [0u8; 4096];
    let n = file.read(&mut head).unwrap_or(0);

    if n >= 4 && head[0..4] == [0x3A, 0xFF, 0x26, 0xED] {
        return ImageFormat::AndroidSparse;
    }
    if n >= 4 && &head[0..4] == b"CrAU" {
        return ImageFormat::PayloadBin;
    }
    if n >= 4 && head[0..4] == [0x50, 0x4B, 0x03, 0x04] {
        return ImageFormat::ZipRom;
    }
    if n >= 8 && &head[0..8] == b"ANDROID!" {
        return ImageFormat::BootImg;
    }
    if n >= 8 && &head[0..8] == b"VNDRBOOT" {
        return ImageFormat::VendorBoot;
    }
    if n >= 4 && &head[0..4] == b"AVB0" {
        return ImageFormat::Vbmeta;
    }
    if n >= 1028 && head[1024..1028] == [0xE2, 0xE1, 0xF5, 0xE0] {
        return ImageFormat::Erofs;
    }
    if n >= 1028 && head[1024..1028] == [0x10, 0x20, 0xF5, 0xF2] {
        return ImageFormat::F2fs;
    }
    if n >= 1082 && head[1080..1082] == [0x53, 0xEF] {
        return ImageFormat::Ext4;
    }
    if file.seek(SeekFrom::Start(4096)).is_ok() {
        let mut lp = [0u8; 4];
        if file.read_exact(&mut lp).is_ok() && lp == [0x67, 0x44, 0x6C, 0x61] {
            return ImageFormat::SuperImg;
        }
    }

    ImageFormat::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn detect_magic_headers() {
        let dir = std::env::temp_dir().join(format!("art_detect_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let cases: &[(&str, &[u8], ImageFormat)] = &[
            ("boot.img", b"ANDROID!\x00\x00\x00\x00", ImageFormat::BootImg),
            ("vendor_boot.img", b"VNDRBOOT\x00\x00\x00\x00", ImageFormat::VendorBoot),
            ("vbmeta.img", b"AVB0\x00\x00\x00\x00", ImageFormat::Vbmeta),
            ("payload.bin", b"CrAU\x00\x00\x00\x02", ImageFormat::PayloadBin),
            ("sparse.img", &[0x3A, 0xFF, 0x26, 0xED, 0, 0, 0, 0], ImageFormat::AndroidSparse),
        ];

        for (name, bytes, expected) in cases {
            let p = dir.join(name);
            let mut f = File::create(&p).unwrap();
            f.write_all(bytes).unwrap();
            assert_eq!(detect_format(&p), *expected, "failed on {name}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
