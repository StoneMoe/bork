use super::*;

#[test]
fn recycled_ranges_do_not_change_the_other_files_verification() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::default();
    let add = |value| BlockIndex::store(vec![[value; 32]; 256], &store, dir.path());
    let first = add(1);
    let index = add(2);
    drop(first);
    let new = add(3);
    assert!(matches!(new, BlockIndex::Disk { offset: 0, .. }));
    assert_eq!(index.load().unwrap(), vec![[2; 32]; 256]);
    drop(new);
    {
        let mut cache = store.lock().unwrap();
        let file = cache.file.as_mut().unwrap();
        file.seek(SeekFrom::End(-1)).unwrap();
        file.write_all(&[0]).unwrap();
    }
    assert_eq!(index.load(), Err(FileError::Integrity));
    drop(index);
    assert!(store.lock().unwrap().file.is_none());
}
