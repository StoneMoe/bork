use super::*;
use bork_core::room::PIECE;
use bytes::Bytes;

async fn request(files: &mut Files, id: TransferId, io: FileIo) -> Result<FileResult, FileError> {
    files.run(id, io, &mut FileCleanup::default());
    let Input::File(reply, result) = files.next().await else {
        unreachable!()
    };
    assert_eq!(reply, id);
    result
}

#[tokio::test]
async fn verified_pieces_can_be_read_during_other_writes_and_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("分片");
    let mut files = Files::new();
    let mut cleanup = FileCleanup::default();
    let source = TransferId([1; 16]);
    let reader = TransferId([2; 16]);
    let other = TransferId([3; 16]);
    files.attach(source, path.clone(), SaveMode::Create);
    request(&mut files, source, FileIo::Create { share: true })
        .await
        .unwrap();

    let tail = Bytes::from_static(b"tail");
    let tail_hash = Sha256::digest(Sha256::digest(&tail)).into();
    let write_tail = |data| FileIo::WritePiece {
        offset: PIECE as u64,
        data,
        expected: tail_hash,
    };
    let bad = write_tail(Bytes::from_static(b"fail"));
    assert!(matches!(
        request(&mut files, source, bad).await,
        Err(FileError::Integrity)
    ));
    let read_tail = || FileIo::ReadShared {
        source,
        offset: PIECE as u64,
        len: tail.len(),
    };
    assert!(matches!(
        request(&mut files, reader, read_tail()).await,
        Err(FileError::Missing)
    ));
    files.run(reader, FileIo::Close, &mut cleanup);

    request(&mut files, source, write_tail(tail.clone()))
        .await
        .unwrap();
    let head = Bytes::from(vec![7; PIECE]);
    let head_hash = Sha256::digest(Sha256::digest(&head[..BLOCK]).repeat(PIECE / BLOCK)).into();
    files.run(
        source,
        FileIo::WritePiece {
            offset: 0,
            data: head.clone(),
            expected: head_hash,
        },
        &mut cleanup,
    );
    // 写入任务取走了目标句柄，另一位成员此时才开始读取已校验的尾片。
    files.run(other, read_tail(), &mut cleanup);
    for _ in 0..2 {
        match files.next().await {
            Input::File(id, Ok(FileResult::Written)) => assert_eq!(id, source),
            Input::File(id, Ok(FileResult::Read(data))) => {
                assert_eq!((id, data), (other, tail.clone()))
            }
            _ => panic!("读写失败"),
        }
    }
    assert!(!path.exists());
    let content = [&head[..], &tail[..]].concat();
    let finalize = FileIo::Finalize(Sha256::digest(&content).into());
    request(&mut files, source, finalize).await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), content);
    let read_head = FileIo::ReadShared {
        source,
        offset: 0,
        len: BLOCK,
    };
    let result = request(&mut files, other, read_head).await;
    assert!(matches!(result, Ok(FileResult::Read(data)) if data == head[..BLOCK]));
    let result = request(&mut files, reader, FileIo::ReadManifest { source }).await;
    assert!(
        matches!(result, Ok(FileResult::Manifest(data)) if data == [head_hash, tail_hash].concat())
    );
    files.stop();
}

#[test]
fn sharing_uses_the_verified_file_and_rejects_later_edits() {
    let dir = tempfile::tempdir().unwrap();
    let actual = dir.path().join("已保存");
    let mut task = Task {
        handle: Handle::Path(actual.clone(), SaveMode::Create),
        canceled: Arc::default(),
        indexes: Arc::default(),
    };
    task.run(FileIo::Create { share: true }).unwrap();
    task.run(FileIo::WritePiece {
        offset: 0,
        data: Bytes::from_static(b"sent"),
        expected: Sha256::digest(Sha256::digest(b"sent")).into(),
    })
    .unwrap();
    task.run(FileIo::Finalize(Sha256::digest(b"sent").into()))
        .unwrap();

    let Handle::Shared(source) = &task.handle else {
        panic!("没有创建共享来源")
    };
    let source = source.clone();
    // 定向发送和接力都只能发送已校验的内容，不能泄露后续修改。
    let read = || FileIo::ReadShared {
        source: TransferId([1; 16]),
        offset: 0,
        len: 4,
    };
    let moved = dir.path().join("已移动");
    assert!(matches!(task.run(read()), Ok(FileResult::Read(data)) if data == b"sent"[..]));
    let active = Arc::downgrade(&source.open().unwrap());
    std::fs::rename(&actual, &moved).unwrap();
    std::fs::write(actual, b"mine").unwrap();
    assert!(matches!(task.run(read()), Ok(FileResult::Read(data)) if data == b"sent"[..]));
    let mut direct = Task {
        handle: Handle::Path(moved.clone(), SaveMode::Create),
        canceled: Arc::default(),
        indexes: Arc::default(),
    };
    direct.run(FileIo::Hash { share: false }).unwrap();
    assert!(matches!(direct.run(read()), Err(FileError::Io)));
    std::fs::write(&moved, b"edit").unwrap();
    assert!(matches!(task.run(read()), Err(FileError::Integrity)));
    assert!(active.upgrade().is_some());
    drop(task);
    assert!(active.upgrade().is_none());
    assert!(matches!(
        source.open().unwrap().read(0, 4),
        Err(FileError::Integrity)
    ));
    std::fs::write(moved, b"").unwrap();
    assert!(matches!(
        direct.run(FileIo::Read { offset: 0, len: 4 }),
        Err(FileError::Integrity)
    ));
}

#[test]
fn bad_digest_never_publishes_and_late_finish_cannot_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("空文件");
    let mut task = Task {
        handle: Handle::Path(path.clone(), SaveMode::Create),
        canceled: Arc::default(),
        indexes: Arc::default(),
    };
    task.run(FileIo::Create { share: false }).unwrap();
    assert!(matches!(
        task.run(FileIo::Finalize([0; 32])),
        Err(FileError::Integrity)
    ));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    task.handle = Handle::Path(path.clone(), SaveMode::Create);
    task.run(FileIo::Create { share: false }).unwrap();
    std::fs::write(&path, b"existing").unwrap();
    let digest = Sha256::digest([]).into();
    assert!(matches!(
        task.run(FileIo::Finalize(digest)),
        Err(FileError::Exists)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"existing");

    task.handle = Handle::Path(path.clone(), SaveMode::from_dialog(&path).unwrap());
    task.run(FileIo::Create { share: false }).unwrap();
    std::fs::rename(&path, dir.path().join("原文件")).unwrap();
    std::fs::write(&path, b"replaced").unwrap();
    assert!(matches!(
        task.run(FileIo::Finalize(digest)),
        Err(FileError::Exists)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"replaced");

    task.handle = Handle::Path(path.clone(), SaveMode::from_dialog(&path).unwrap());
    task.run(FileIo::Create { share: true }).unwrap();
    task.run(FileIo::Finalize(digest)).unwrap();
    assert!(std::fs::read(path).unwrap().is_empty());
}
