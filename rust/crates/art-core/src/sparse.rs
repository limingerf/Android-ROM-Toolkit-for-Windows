//! 纯 Rust 实现的 Android Sparse Image (0xED26FF3A) 编码与解码：
//! 支持 CHUNK_TYPE_RAW (0xCAC1)、FILL (0xCAC2)、DONT_CARE (0xCAC3)、CRC32 (0xCAC4)。

use crate::task::TaskContext;
use crate::{ArtError, ArtResult};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const SPARSE_HEADER_MAGIC: u32 = 0xED26_FF3A;
const SPARSE_HEADER_SIZE: u16 = 28;
const CHUNK_HEADER_SIZE: u16 = 12;

const CHUNK_TYPE_RAW: u16 = 0xCAC1;
const CHUNK_TYPE_FILL: u16 = 0xCAC2;
const CHUNK_TYPE_DONT_CARE: u16 = 0xCAC3;
const CHUNK_TYPE_CRC32: u16 = 0xCAC4;

#[derive(Debug, Clone, Copy)]
pub struct SparseHeader {
    pub major_version: u16,
    pub minor_version: u16,
    pub file_hdr_sz: u16,
    pub chunk_hdr_sz: u16,
    pub blk_sz: u32,
    pub total_blks: u32,
    pub total_chunks: u32,
    pub image_checksum: u32,
}

impl SparseHeader {
    pub fn read_from<R: Read>(r: &mut R) -> ArtResult<Self> {
        let mut buf = [0u8; 28];
        r.read_exact(&mut buf)?;
        let magic = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        if magic != SPARSE_HEADER_MAGIC {
            return Err(ArtError::InvalidFormat("非 Android Sparse 镜像（魔数不匹配）".into()));
        }
        Ok(Self {
            major_version: u16::from_le_bytes(buf[4..6].try_into().unwrap()),
            minor_version: u16::from_le_bytes(buf[6..8].try_into().unwrap()),
            file_hdr_sz: u16::from_le_bytes(buf[8..10].try_into().unwrap()),
            chunk_hdr_sz: u16::from_le_bytes(buf[10..12].try_into().unwrap()),
            blk_sz: u32::from_le_bytes(buf[12..16].try_into().unwrap()),
            total_blks: u32::from_le_bytes(buf[16..20].try_into().unwrap()),
            total_chunks: u32::from_le_bytes(buf[20..24].try_into().unwrap()),
            image_checksum: u32::from_le_bytes(buf[24..28].try_into().unwrap()),
        })
    }

    fn write_to<W: Write>(&self, w: &mut W) -> ArtResult<()> {
        w.write_all(&SPARSE_HEADER_MAGIC.to_le_bytes())?;
        w.write_all(&self.major_version.to_le_bytes())?;
        w.write_all(&self.minor_version.to_le_bytes())?;
        w.write_all(&self.file_hdr_sz.to_le_bytes())?;
        w.write_all(&self.chunk_hdr_sz.to_le_bytes())?;
        w.write_all(&self.blk_sz.to_le_bytes())?;
        w.write_all(&self.total_blks.to_le_bytes())?;
        w.write_all(&self.total_chunks.to_le_bytes())?;
        w.write_all(&self.image_checksum.to_le_bytes())?;
        Ok(())
    }
}

/// 将 Android Sparse 镜像流式转换为 Raw 镜像（等价 `simg2img`）。
pub fn sparse_to_raw(input: &Path, output: &Path, ctx: &TaskContext) -> ArtResult<u64> {
    let mut reader = BufReader::new(File::open(input)?);
    let hdr = SparseHeader::read_from(&mut reader)?;
    if hdr.file_hdr_sz > SPARSE_HEADER_SIZE {
        let extra = (hdr.file_hdr_sz - SPARSE_HEADER_SIZE) as i64;
        reader.seek(SeekFrom::Current(extra))?;
    }

    let mut writer = BufWriter::new(File::create(output)?);
    let blk_sz = hdr.blk_sz as usize;
    let mut copy_buf = vec![0u8; blk_sz.max(65536)];
    let mut written_bytes: u64 = 0;

    for idx in 0..hdr.total_chunks {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        let mut ch = [0u8; 12];
        reader.read_exact(&mut ch)?;
        let chunk_type = u16::from_le_bytes(ch[0..2].try_into().unwrap());
        let chunk_sz = u32::from_le_bytes(ch[4..8].try_into().unwrap()) as u64;
        let total_sz = u32::from_le_bytes(ch[8..12].try_into().unwrap()) as u64;

        if hdr.chunk_hdr_sz > CHUNK_HEADER_SIZE {
            reader.seek(SeekFrom::Current((hdr.chunk_hdr_sz - CHUNK_HEADER_SIZE) as i64))?;
        }
        let data_sz = total_sz.saturating_sub(hdr.chunk_hdr_sz as u64);
        let out_bytes = chunk_sz * hdr.blk_sz as u64;

        match chunk_type {
            CHUNK_TYPE_RAW => {
                let mut remaining = data_sz;
                while remaining > 0 {
                    let to_read = remaining.min(copy_buf.len() as u64) as usize;
                    reader.read_exact(&mut copy_buf[..to_read])?;
                    writer.write_all(&copy_buf[..to_read])?;
                    remaining -= to_read as u64;
                }
                written_bytes += data_sz;
            }
            CHUNK_TYPE_FILL => {
                let mut fill = [0u8; 4];
                reader.read_exact(&mut fill)?;
                let mut block = vec![0u8; blk_sz];
                for chunk in block.chunks_exact_mut(4) {
                    chunk.copy_from_slice(&fill);
                }
                for _ in 0..chunk_sz {
                    writer.write_all(&block)?;
                }
                written_bytes += out_bytes;
            }
            CHUNK_TYPE_DONT_CARE => {
                let zeros = vec![0u8; blk_sz];
                for _ in 0..chunk_sz {
                    writer.write_all(&zeros)?;
                }
                written_bytes += out_bytes;
            }
            CHUNK_TYPE_CRC32 => {
                let mut crc = [0u8; 4];
                reader.read_exact(&mut crc)?;
            }
            other => {
                return Err(ArtError::InvalidFormat(format!(
                    "未知 Sparse Chunk 类型: 0x{other:04X}"
                )));
            }
        }

        if hdr.total_chunks > 0 && (idx % 32 == 0 || idx + 1 == hdr.total_chunks) {
            let pct = (((idx + 1) as u64 * 100) / hdr.total_chunks as u64) as u8;
            ctx.progress(pct, format!("Sparse -> RAW ({}/{})", idx + 1, hdr.total_chunks));
        }
    }

    writer.flush()?;
    Ok(written_bytes)
}

/// 将 Raw 镜像编码为 Android Sparse 镜像（等价 `img2simg`），自动折叠全零块为 DONT_CARE。
pub fn raw_to_sparse(input: &Path, output: &Path, block_size: u32, ctx: &TaskContext) -> ArtResult<u64> {
    let blk_sz = if block_size == 0 { 4096 } else { block_size };
    let file_len = input.metadata()?.len();
    let total_blks = file_len.div_ceil(blk_sz as u64) as u32;

    let mut reader = BufReader::new(File::open(input)?);
    let mut out_file = File::create(output)?;
    // 预留 28 字节文件头，写完所有 chunk 后回填 total_chunks
    out_file.write_all(&[0u8; 28])?;

    let mut total_chunks: u32 = 0;
    let mut raw_run: Vec<u8> = Vec::new();
    let mut zero_run: u32 = 0;
    let mut block = vec![0u8; blk_sz as usize];
    const MAX_RAW_BLOCKS: usize = 4096; // 每次最多 16MB RAW chunk

    let flush_raw = |out: &mut File, buf: &mut Vec<u8>, chunks: &mut u32| -> ArtResult<()> {
        if buf.is_empty() {
            return Ok(());
        }
        let blks = (buf.len() / blk_sz as usize) as u32;
        let total_sz = CHUNK_HEADER_SIZE as u32 + buf.len() as u32;
        out.write_all(&CHUNK_TYPE_RAW.to_le_bytes())?;
        out.write_all(&0u16.to_le_bytes())?;
        out.write_all(&blks.to_le_bytes())?;
        out.write_all(&total_sz.to_le_bytes())?;
        out.write_all(buf)?;
        buf.clear();
        *chunks += 1;
        Ok(())
    };

    let flush_zero = |out: &mut File, zeros: &mut u32, chunks: &mut u32| -> ArtResult<()> {
        if *zeros == 0 {
            return Ok(());
        }
        out.write_all(&CHUNK_TYPE_DONT_CARE.to_le_bytes())?;
        out.write_all(&0u16.to_le_bytes())?;
        out.write_all(&zeros.to_le_bytes())?;
        out.write_all(&(CHUNK_HEADER_SIZE as u32).to_le_bytes())?;
        *zeros = 0;
        *chunks += 1;
        Ok(())
    };

    for blk_idx in 0..total_blks {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        block.fill(0);
        let mut read_total = 0;
        while read_total < block.len() {
            let n = reader.read(&mut block[read_total..])?;
            if n == 0 {
                break;
            }
            read_total += n;
        }

        let is_zero = block.iter().all(|&b| b == 0);
        if is_zero {
            flush_raw(&mut out_file, &mut raw_run, &mut total_chunks)?;
            zero_run += 1;
        } else {
            flush_zero(&mut out_file, &mut zero_run, &mut total_chunks)?;
            raw_run.extend_from_slice(&block);
            if raw_run.len() >= MAX_RAW_BLOCKS * blk_sz as usize {
                flush_raw(&mut out_file, &mut raw_run, &mut total_chunks)?;
            }
        }

        if total_blks > 0 && (blk_idx % 512 == 0 || blk_idx + 1 == total_blks) {
            let pct = (((blk_idx + 1) as u64 * 100) / total_blks as u64) as u8;
            ctx.progress(pct, format!("RAW -> Sparse ({}/{})", blk_idx + 1, total_blks));
        }
    }

    flush_raw(&mut out_file, &mut raw_run, &mut total_chunks)?;
    flush_zero(&mut out_file, &mut zero_run, &mut total_chunks)?;

    let out_len = out_file.stream_position()?;
    out_file.seek(SeekFrom::Start(0))?;
    let hdr = SparseHeader {
        major_version: 1,
        minor_version: 0,
        file_hdr_sz: SPARSE_HEADER_SIZE,
        chunk_hdr_sz: CHUNK_HEADER_SIZE,
        blk_sz,
        total_blks,
        total_chunks,
        image_checksum: 0,
    };
    hdr.write_to(&mut out_file)?;
    out_file.flush()?;
    Ok(out_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_raw_sparse_raw() {
        let dir = std::env::temp_dir().join("art_sparse_test");
        let _ = std::fs::create_dir_all(&dir);
        let raw_in = dir.join("in.img");
        let sparse_mid = dir.join("mid.simg");
        let raw_out = dir.join("out.img");

        let mut data = vec![0u8; 4096 * 4];
        data[0..12].copy_from_slice(b"HELLO_SPARSE");
        data[4096 * 3..4096 * 3 + 8].copy_from_slice(b"TAIL_BLK");
        std::fs::write(&raw_in, &data).unwrap();

        let ctx = TaskContext::noop();
        raw_to_sparse(&raw_in, &sparse_mid, 4096, &ctx).unwrap();
        sparse_to_raw(&sparse_mid, &raw_out, &ctx).unwrap();

        assert_eq!(std::fs::read(&raw_out).unwrap(), data);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
