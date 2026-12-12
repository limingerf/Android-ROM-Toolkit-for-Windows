//! 纯 Rust `payload.bin` (CrAU v2) 解析与提取器：
//! 支持直接提取 REPLACE / ZERO / REPLACE_BZ / REPLACE_XZ / ZSTD 操作；
//! 遇到不支持的增量差分操作时返回明确提示。

use crate::task::TaskContext;
use crate::{ArtError, ArtResult};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayloadPartitionSummary {
    pub name: String,
    pub size_bytes: u64,
    pub operations_count: usize,
}

pub fn list_payload_partitions(payload_path: &Path) -> ArtResult<Vec<PayloadPartitionSummary>> {
    let archive = parse_payload(payload_path)?;
    Ok(archive
        .partitions
        .into_iter()
        .map(|p| PayloadPartitionSummary {
            name: p.name,
            size_bytes: p.size,
            operations_count: p.operations.len(),
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct PayloadOp {
    pub op_type: u32,
    pub data_offset: u64,
    pub data_length: u64,
    pub dst_extents: Vec<(u64, u64)>,
}

#[derive(Debug, Clone)]
pub struct PayloadPartition {
    pub name: String,
    pub size: u64,
    pub operations: Vec<PayloadOp>,
}

pub struct PayloadArchive {
    pub block_size: u64,
    pub data_base_offset: u64,
    pub partitions: Vec<PayloadPartition>,
}

fn read_varint(buf: &[u8], pos: &mut usize) -> ArtResult<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 64 {
            break;
        }
    }
    Err(ArtError::InvalidFormat("Protobuf varint 截断".into()))
}

fn skip_field(buf: &[u8], pos: &mut usize, wire_type: u64) -> ArtResult<()> {
    match wire_type {
        0 => {
            let _ = read_varint(buf, pos)?;
        }
        1 => *pos = (*pos + 8).min(buf.len()),
        2 => {
            let len = read_varint(buf, pos)? as usize;
            *pos = (*pos + len).min(buf.len());
        }
        5 => *pos = (*pos + 4).min(buf.len()),
        _ => return Err(ArtError::InvalidFormat(format!("未知 Protobuf wire_type: {wire_type}"))),
    }
    Ok(())
}

fn parse_extent(buf: &[u8]) -> ArtResult<(u64, u64)> {
    let mut pos = 0;
    let (mut start_block, mut num_blocks) = (0u64, 0u64);
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (1, 0) => start_block = read_varint(buf, &mut pos)?,
            (2, 0) => num_blocks = read_varint(buf, &mut pos)?,
            (_, wt) => skip_field(buf, &mut pos, wt)?,
        }
    }
    Ok((start_block, num_blocks))
}

fn parse_operation(buf: &[u8]) -> ArtResult<PayloadOp> {
    let mut pos = 0;
    let mut op = PayloadOp {
        op_type: 0,
        data_offset: 0,
        data_length: 0,
        dst_extents: Vec::new(),
    };
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (1, 0) => op.op_type = read_varint(buf, &mut pos)? as u32,
            (2, 0) => op.data_offset = read_varint(buf, &mut pos)?,
            (3, 0) => op.data_length = read_varint(buf, &mut pos)?,
            (6, 2) => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = (pos + len).min(buf.len());
                op.dst_extents.push(parse_extent(&buf[pos..end])?);
                pos = end;
            }
            (_, wt) => skip_field(buf, &mut pos, wt)?,
        }
    }
    Ok(op)
}

fn parse_partition_info_size(buf: &[u8]) -> ArtResult<u64> {
    let mut pos = 0;
    let mut size = 0u64;
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (1, 0) => size = read_varint(buf, &mut pos)?,
            (_, wt) => skip_field(buf, &mut pos, wt)?,
        }
    }
    Ok(size)
}

fn parse_partition(buf: &[u8]) -> ArtResult<PayloadPartition> {
    let mut pos = 0;
    let mut part = PayloadPartition {
        name: String::new(),
        size: 0,
        operations: Vec::new(),
    };
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (1, 2) => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = (pos + len).min(buf.len());
                part.name = String::from_utf8_lossy(&buf[pos..end]).to_string();
                pos = end;
            }
            (7, 2) => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = (pos + len).min(buf.len());
                part.size = parse_partition_info_size(&buf[pos..end])?;
                pos = end;
            }
            (8, 2) => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = (pos + len).min(buf.len());
                part.operations.push(parse_operation(&buf[pos..end])?);
                pos = end;
            }
            (_, wt) => skip_field(buf, &mut pos, wt)?,
        }
    }
    Ok(part)
}

pub fn parse_payload(path: &Path) -> ArtResult<PayloadArchive> {
    let mut f = File::open(path)?;
    let mut header = [0u8; 24];
    f.read_exact(&mut header)?;
    if &header[0..4] != b"CrAU" {
        return Err(ArtError::InvalidFormat("非 payload.bin（缺少 CrAU 魔数）".into()));
    }
    let version = u64::from_be_bytes(header[4..12].try_into().unwrap());
    if version != 2 {
        return Err(ArtError::InvalidFormat(format!("暂仅支持 payload v2，当前版本: {version}")));
    }
    let manifest_len = u64::from_be_bytes(header[12..20].try_into().unwrap()) as usize;
    let sig_len = u32::from_be_bytes(header[20..24].try_into().unwrap()) as u64;

    let mut manifest = vec![0u8; manifest_len];
    f.read_exact(&mut manifest)?;
    let data_base_offset = 24 + manifest_len as u64 + sig_len;

    let mut pos = 0;
    let mut block_size = 4096u64;
    let mut partitions = Vec::new();
    while pos < manifest.len() {
        let tag = read_varint(&manifest, &mut pos)?;
        match (tag >> 3, tag & 7) {
            (3, 0) => block_size = read_varint(&manifest, &mut pos)?,
            (13, 2) => {
                let len = read_varint(&manifest, &mut pos)? as usize;
                let end = (pos + len).min(manifest.len());
                partitions.push(parse_partition(&manifest[pos..end])?);
                pos = end;
            }
            (_, wt) => skip_field(&manifest, &mut pos, wt)?,
        }
    }

    Ok(PayloadArchive {
        block_size,
        data_base_offset,
        partitions,
    })
}

pub fn extract_payload(
    payload_path: &Path,
    out_dir: &Path,
    only_partitions: Option<&[String]>,
    ctx: &TaskContext,
) -> ArtResult<Vec<String>> {
    let archive = parse_payload(payload_path)?;
    std::fs::create_dir_all(out_dir)?;
    let mut reader = File::open(payload_path)?;
    let mut extracted = Vec::new();

    let targets: Vec<&PayloadPartition> = archive
        .partitions
        .iter()
        .filter(|p| {
            only_partitions
                .map(|list| list.is_empty() || list.iter().any(|x| x == &p.name))
                .unwrap_or(true)
        })
        .collect();

    let total_parts = targets.len().max(1);
    for (p_idx, part) in targets.iter().enumerate() {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        let out_path = out_dir.join(format!("{}.img", part.name));
        ctx.log("INFO", format!("提取 payload 分区: {}.img", part.name));
        let mut out = File::create(&out_path)?;
        if part.size > 0 {
            out.set_len(part.size)?;
        }

        let zero_chunk = vec![0u8; 1024 * 1024];
        for op in &part.operations {
            if ctx.is_cancelled() {
                return Err(ArtError::Cancelled);
            }
            // 6: ZERO, 7: DISCARD — 流式写零，避免大分区分配数百 MB 临时零缓冲
            if op.op_type == 6 || op.op_type == 7 {
                for &(start_blk, num_blks) in &op.dst_extents {
                    out.seek(SeekFrom::Start(start_blk * archive.block_size))?;
                    let mut remaining = num_blks * archive.block_size;
                    while remaining > 0 {
                        let to_write = remaining.min(zero_chunk.len() as u64) as usize;
                        out.write_all(&zero_chunk[..to_write])?;
                        remaining -= to_write as u64;
                    }
                }
                continue;
            }
            let decoded: Vec<u8> = match op.op_type {
                // 0: REPLACE, 1: REPLACE_BZ, 8: REPLACE_XZ, 14: ZSTD
                0 => {
                    let mut raw = vec![0u8; op.data_length as usize];
                    reader.seek(SeekFrom::Start(archive.data_base_offset + op.data_offset))?;
                    reader.read_exact(&mut raw)?;
                    raw
                }
                1 => {
                    let mut compressed = vec![0u8; op.data_length as usize];
                    reader.seek(SeekFrom::Start(archive.data_base_offset + op.data_offset))?;
                    reader.read_exact(&mut compressed)?;
                    let mut dec = bzip2_rs::DecoderReader::new(Cursor::new(compressed));
                    let mut buf = Vec::new();
                    dec.read_to_end(&mut buf)?;
                    buf
                }
                8 => {
                    let mut compressed = vec![0u8; op.data_length as usize];
                    reader.seek(SeekFrom::Start(archive.data_base_offset + op.data_offset))?;
                    reader.read_exact(&mut compressed)?;
                    let mut buf = Vec::new();
                    lzma_rs::xz_decompress(&mut BufReader::new(Cursor::new(compressed)), &mut buf)
                        .map_err(|e| ArtError::InvalidFormat(format!("XZ 解压失败: {e}")))?;
                    buf
                }
                14 => {
                    let mut compressed = vec![0u8; op.data_length as usize];
                    reader.seek(SeekFrom::Start(archive.data_base_offset + op.data_offset))?;
                    reader.read_exact(&mut compressed)?;
                    let mut dec = ruzstd::StreamingDecoder::new(Cursor::new(compressed))
                        .map_err(|e| ArtError::InvalidFormat(format!("ZSTD 解压失败: {e}")))?;
                    let mut buf = Vec::new();
                    dec.read_to_end(&mut buf)?;
                    buf
                }
                other => {
                    return Err(ArtError::InvalidFormat(format!(
                        "分区 {} 包含增量/不支持的操作类型 ({other})，请使用完整卡刷包",
                        part.name
                    )));
                }
            };

            let mut cursor = 0usize;
            for &(start_blk, num_blks) in &op.dst_extents {
                let bytes_len = (num_blks * archive.block_size) as usize;
                let end = (cursor + bytes_len).min(decoded.len());
                out.seek(SeekFrom::Start(start_blk * archive.block_size))?;
                if cursor < end {
                    out.write_all(&decoded[cursor..end])?;
                }
                cursor = end;
            }
        }
        out.flush()?;
        extracted.push(part.name.clone());
        let pct = (((p_idx + 1) * 100) / total_parts) as u8;
        ctx.progress(pct, format!("提取 payload ({}/{})", p_idx + 1, total_parts));
    }

    Ok(extracted)
}
