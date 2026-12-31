use bork_core::room::{BLOCK, FileError, FileIo, FileResult, PIECE, TransferId};
use bytes::Bytes;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

// 模拟同一份源文件。每个块内容不同，能识别拼错顺序或把某片写到错误位置。
#[derive(Default)]
pub(crate) struct TestFiles {
    pub(crate) data: Bytes,
    pub(crate) manifests: usize,
    pub(crate) reads: Vec<(usize, u64)>, // 包含仍在等待磁盘的读请求。
    pub(crate) read_limit: Option<usize>, // 只完成前几次读取。
    pub(crate) pieces: BTreeSet<(usize, TransferId, u64)>,
    pub(crate) fail_save: bool,
}

impl TestFiles {
    pub(crate) fn new(size: usize) -> Self {
        Self {
            data: (0..size).map(|i| (i / BLOCK) as u8).collect(),
            ..Self::default()
        }
    }

    // 写入时只校验了收到的片。还要检查有没有漏片就报告完成。
    pub(crate) fn assert_complete(&self, owner: usize, id: TransferId) {
        for offset in (0..self.data.len()).step_by(PIECE) {
            assert!(
                self.pieces.contains(&(owner, id, offset as u64)),
                "成员 {owner} 缺少偏移 {offset} 的文件片"
            );
        }
    }

    fn piece_digest(data: &[u8]) -> [u8; 32] {
        let mut hash = Sha256::new();
        for block in data.chunks(BLOCK) {
            hash.update(Sha256::digest(block));
        }
        hash.finalize().into()
    }

    fn manifest(&self) -> Bytes {
        self.data
            .chunks(PIECE)
            .flat_map(Self::piece_digest)
            .collect()
    }

    fn read(&self, offset: u64, len: usize) -> FileResult {
        let start = offset as usize;
        FileResult::Read(self.data.slice(start..start + len))
    }

    fn hash(&mut self, owner: usize, id: TransferId, share: bool) -> FileResult {
        let mut root = [0; 32];
        if share {
            for offset in (0..self.data.len()).step_by(PIECE) {
                self.pieces.insert((owner, id, offset as u64));
            }
            root = Sha256::digest(self.manifest()).into();
        }
        FileResult::Hashed {
            size: self.data.len() as u64,
            digest: Sha256::digest(&self.data).into(),
            root,
        }
    }

    pub(crate) fn run(
        &mut self,
        owner: usize,
        id: TransferId,
        job: FileIo,
    ) -> Option<Result<FileResult, FileError>> {
        let result = match job {
            FileIo::Hash { share } => self.hash(owner, id, share),
            FileIo::Create { .. } => FileResult::Created,
            FileIo::Read { offset, len } => self.read(offset, len),
            FileIo::ReadManifest { .. } => {
                self.manifests += 1;
                FileResult::Manifest(self.manifest())
            }
            FileIo::ReadShared {
                source,
                offset,
                len,
            } => {
                let piece = offset - offset % PIECE as u64;
                assert!(
                    self.pieces.contains(&(owner, source, piece)),
                    "读取未验证的片"
                );
                self.reads.push((owner, offset));
                if self
                    .read_limit
                    .is_some_and(|limit| self.reads.len() > limit)
                {
                    return None;
                }
                self.read(offset, len)
            }
            FileIo::Write(_) => FileResult::Written,
            FileIo::WritePiece {
                offset,
                data,
                expected,
            } => {
                let start = offset as usize;
                let end = (start + PIECE).min(self.data.len());
                assert_eq!(expected, Self::piece_digest(&data));
                assert!(data == self.data[start..end]);
                assert!(self.pieces.insert((owner, id, offset)), "重复写入同一片");
                FileResult::Written
            }
            FileIo::Finalize(_) if self.fail_save => return Some(Err(FileError::Io)),
            FileIo::Finalize(expected) => {
                assert_eq!(expected, Sha256::digest(&self.data)[..]);
                FileResult::Saved
            }
            FileIo::Close => {
                self.pieces
                    .retain(|&(peer, file, _)| (peer, file) != (owner, id));
                return None;
            }
        };
        Some(Ok(result))
    }
}
