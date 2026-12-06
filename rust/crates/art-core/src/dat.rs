//! 纯 Rust 实现的 `.new.dat.br` Brotli 编解码与 `sdat2img` / `img2sdat` (v4) 转换。

use crate::task::TaskContext;
use crate::{ArtError, ArtResult};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const BLOCK_SIZE: u64 = 4096;

pub fn decompress_brotli(input: &Path, output: &Path, ctx: &TaskContext) -> ArtResult<u64> {
    ctx.log("INFO", format!("Brotli 解压: {}", input.display()));
    let mut reader = brotli::Decompressor::new(BufReader::new(File::open(input)?), 65536);
    let mut writer = BufWriter::new(File::create(output)?);
    let mut buf = vec![0u8; 65536];
    let mut total: u64 = 0;
    loop {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        total += n as u64;
    }
    writer.flush()?;
    Ok(total)
}

pub fn compress_brotli(input: &Path, output: &Path, quality: u32, ctx: &TaskContext) -> ArtResult<u64> {
    ctx.log("INFO", format!("Brotli 压缩 (level={quality}): {}", input.display()));
    let mut reader = BufReader::new(File::open(input)?);
    let mut writer = brotli::CompressorWriter::new(
        BufWriter::new(File::create(output)?),
        65536,
        quality.clamp(1, 11),
        22,
    );
    let mut buf = vec![0u8; 65536];
    let mut total: u64 = 0;
    loop {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        total += n as u64;
    }
    writer.flush()?;
    Ok(total)
}

fn parse_range_set(spec: &str) -> ArtResult<Vec<(u64, u64)>> {
    let nums: Vec<u64> = spec
        .split(',')
        .map(|s| s.trim().parse::<u64>())
        .collect::<Result<_, _>>()
        .map_err(|_| ArtError::InvalidFormat(format!("无效的 RangeSet: {spec}")))?;
    if nums.is_empty() || nums[0] as usize != nums.len() - 1 || (nums.len() - 1) % 2 != 0 {
        return Err(ArtError::InvalidFormat(format!("RangeSet 长度不匹配: {spec}")));
    }
    let mut out = Vec::with_capacity((nums.len() - 1) / 2);
    for pair in nums[1..].chunks_exact(2) {
        out.push((pair[0], pair[1]));
    }
    Ok(out)
}

/// 等价 `sdat2img`：将 `<part>.transfer.list` + `<part>.new.dat` 还原为 Raw `.img`。
pub fn sdat_to_img(
    transfer_list: &Path,
    new_dat: &Path,
    output_img: &Path,
    ctx: &TaskContext,
) -> ArtResult<u64> {
    let tf = BufReader::new(File::open(transfer_list)?);
    let lines: Vec<String> = tf.lines().collect::<Result<_, _>>()?;
    if lines.len() < 4 {
        return Err(ArtError::InvalidFormat("transfer.list 行数不足".into()));
    }

    let version: u32 = lines[0].trim().parse().unwrap_or(4);
    let start_line = if version >= 2 { 4 } else { 2 };

    let mut commands: Vec<(String, Vec<(u64, u64)>)> = Vec::new();
    let mut max_block: u64 = 0;

    for line in &lines[start_line..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, ' ');
        let cmd = parts.next().unwrap_or_default();
        if matches!(cmd, "new" | "erase" | "zero") {
            if let Some(arg) = parts.next() {
                let ranges = parse_range_set(arg)?;
                for &(_, end) in &ranges {
                    max_block = max_block.max(end);
                }
                commands.push((cmd.to_string(), ranges));
            }
        }
    }

    let mut dat_reader = BufReader::new(File::open(new_dat)?);
    let mut out = File::create(output_img)?;
    let total_size = max_block * BLOCK_SIZE;
    out.set_len(total_size)?;

    let mut buf = vec![0u8; 65536];
    for (cmd, ranges) in commands {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        if cmd == "new" {
            for (begin, end) in ranges {
                out.seek(SeekFrom::Start(begin * BLOCK_SIZE))?;
                let mut remaining = (end - begin) * BLOCK_SIZE;
                while remaining > 0 {
                    let chunk = remaining.min(buf.len() as u64) as usize;
                    dat_reader.read_exact(&mut buf[..chunk])?;
                    out.write_all(&buf[..chunk])?;
                    remaining -= chunk as u64;
                }
            }
        }
    }
    out.flush()?;
    Ok(total_size)
}

/// 等价 `img2sdat` (v4)：将 Raw `.img` 打包为 `<part>.transfer.list` + `<part>.new.dat` + `<part>.patch.dat`。
pub fn img_to_sdat(
    raw_img: &Path,
    out_dir: &Path,
    partition: &str,
    ctx: &TaskContext,
) -> ArtResult<(std::path::PathBuf, std::path::PathBuf)> {
    let file_len = raw_img.metadata()?.len();
    let total_blocks = file_len.div_ceil(BLOCK_SIZE);

    let transfer_path = out_dir.join(format!("{partition}.transfer.list"));
    let new_dat_path = out_dir.join(format!("{partition}.new.dat"));
    let patch_dat_path = out_dir.join(format!("{partition}.patch.dat"));
    File::create(&patch_dat_path)?;

    let mut reader = BufReader::new(File::open(raw_img)?);
    let mut writer = BufWriter::new(File::create(&new_dat_path)?);
    let mut block = vec![0u8; BLOCK_SIZE as usize];
    let mut non_zero_ranges: Vec<(u64, u64)> = Vec::new();
    let mut zero_ranges: Vec<(u64, u64)> = Vec::new();
    let mut new_blocks: u64 = 0;

    let push_range = |ranges: &mut Vec<(u64, u64)>, blk: u64| {
        if let Some(last) = ranges.last_mut() {
            if last.1 == blk {
                last.1 = blk + 1;
                return;
            }
        }
        ranges.push((blk, blk + 1));
    };

    for blk in 0..total_blocks {
        if ctx.is_cancelled() {
            return Err(ArtError::Cancelled);
        }
        block.fill(0);
        let mut got = 0;
        while got < block.len() {
            let n = reader.read(&mut block[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if block.iter().all(|&b| b == 0) {
            push_range(&mut zero_ranges, blk);
        } else {
            writer.write_all(&block)?;
            push_range(&mut non_zero_ranges, blk);
            new_blocks += 1;
        }
    }
    writer.flush()?;

    let format_ranges = |ranges: &[(u64, u64)]| -> String {
        let mut parts = Vec::with_capacity(1 + ranges.len() * 2);
        parts.push((ranges.len() * 2).to_string());
        for &(s, e) in ranges {
            parts.push(s.to_string());
            parts.push(e.to_string());
        }
        parts.join(",")
    };

    let mut tf = BufWriter::new(File::create(&transfer_path)?);
    writeln!(tf, "4")?;
    writeln!(tf, "{new_blocks}")?;
    writeln!(tf, "0")?;
    writeln!(tf, "0")?;
    if !zero_ranges.is_empty() {
        writeln!(tf, "erase {}", format_ranges(&zero_ranges))?;
    }
    if !non_zero_ranges.is_empty() {
        writeln!(tf, "new {}", format_ranges(&non_zero_ranges))?;
    }
    tf.flush()?;

    Ok((transfer_path, new_dat_path))
}
