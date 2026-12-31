//! 房间文件按片乱序写入。只有整片校验通过并写完，才能按块提供给其他成员。
use super::{checked_read, problem};
use bork_core::room::{BLOCK, FileError, FileResult, MAX_FILE_BYTES, PIECE};
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Seek, SeekFrom, Write},
    sync::Mutex,
};
use tempfile::NamedTempFile;

fn piece_digest(blocks: &[[u8; 32]]) -> [u8; 32] {
    Sha256::digest(blocks.as_flattened()).into()
}

pub(super) fn manifest(blocks: &[[u8; 32]]) -> Bytes {
    let pieces = blocks.chunks(PIECE / BLOCK);
    let mut bytes = Vec::with_capacity(pieces.len() * 32);
    for piece in pieces {
        bytes.extend_from_slice(&piece_digest(piece));
    }
    bytes.into()
}

pub(super) struct PartialFile {
    reader: Mutex<File>,
    blocks: Mutex<Vec<Option<[u8; 32]>>>,
}

impl PartialFile {
    pub(super) fn new(temp: &NamedTempFile) -> Result<Self, FileError> {
        // 独立游标允许接收任务写入其他片或做最终校验。提交后已有的上传仍能读同一文件。
        Ok(Self {
            reader: Mutex::new(temp.reopen().map_err(problem)?),
            blocks: Mutex::default(),
        })
    }

    pub(super) fn write(
        &self,
        temp: &mut NamedTempFile,
        offset: u64,
        data: &[u8],
        expected: [u8; 32],
    ) -> Result<FileResult, FileError> {
        if data.is_empty()
            || data.len() > PIECE
            || !offset.is_multiple_of(PIECE as u64)
            || offset > MAX_FILE_BYTES - data.len() as u64
        {
            return Err(FileError::Integrity);
        }
        let hashes: Vec<_> = data
            .chunks(BLOCK)
            .map(|b| Sha256::digest(b).into())
            .collect();
        if piece_digest(&hashes) != expected {
            return Err(FileError::Integrity);
        }
        temp.seek(SeekFrom::Start(offset)).map_err(problem)?;
        temp.write_all(data).map_err(problem)?;

        let mut blocks = self.blocks.lock().map_err(|_| FileError::Io)?;
        let first = offset as usize / BLOCK;
        let end = first + hashes.len();
        if end > blocks.len() {
            blocks.resize(end, None);
        }
        for (slot, hash) in blocks[first..end].iter_mut().zip(hashes) {
            *slot = Some(hash);
        }
        Ok(FileResult::Written)
    }

    pub(super) fn read(&self, offset: u64, len: usize) -> Result<FileResult, FileError> {
        let expected = self
            .blocks
            .lock()
            .map_err(|_| FileError::Io)?
            .get((offset / BLOCK as u64) as usize)
            .copied()
            .flatten()
            .ok_or(FileError::Missing)?;
        checked_read(&self.reader, offset, len, expected)
    }

    pub(super) fn verified_blocks(&self) -> Result<Vec<[u8; 32]>, FileError> {
        self.blocks
            .lock()
            .map_err(|_| FileError::Io)?
            .iter()
            .copied()
            .collect::<Option<_>>()
            .ok_or(FileError::Integrity)
    }
}
