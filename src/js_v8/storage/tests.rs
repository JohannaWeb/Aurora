use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::store::StorageError;
use super::*;

fn unique_temp_path(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("aurora-storage-test-{}-{n}", std::process::id()))
        .join(format!("{label}.json"))
}

#[test]
fn persists_origin_partitioned_keys_across_restarts() {
    let path = unique_temp_path("restart");
    let _ = fs::remove_file(&path);

    {
        let store = StorageStore::new();
        store.persist_to(path.clone());
        store
            .set_item("https://www.youtube.com", "theme".into(), "dark".into())
            .unwrap();
        store
            .set_item("https://www.youtube.com", "temp".into(), "gone".into())
            .unwrap();
        store.remove_item("https://www.youtube.com", "temp");
        store
            .set_item("https://example.com", "theme".into(), "light".into())
            .unwrap();
    }

    let reloaded = StorageStore::new();
    reloaded.persist_to(path.clone());
    assert_eq!(
        reloaded
            .get_item("https://www.youtube.com", "theme")
            .as_deref(),
        Some("dark")
    );
    assert_eq!(reloaded.get_item("https://www.youtube.com", "temp"), None);
    assert_eq!(reloaded.len("https://www.youtube.com"), 1);
    assert_eq!(
        reloaded.get_item("https://example.com", "theme").as_deref(),
        Some("light")
    );
    assert_eq!(reloaded.get_item("https://other.test", "theme"), None);

    reloaded.clear("https://example.com");
    reloaded.flush();
    let after_clear = StorageStore::new();
    after_clear.persist_to(path.clone());
    assert_eq!(after_clear.len("https://example.com"), 0);
    assert_eq!(
        after_clear
            .get_item("https://www.youtube.com", "theme")
            .as_deref(),
        Some("dark")
    );

    let _ = fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
fn corrupt_storage_file_starts_empty_and_recovers_on_write() {
    let path = unique_temp_path("corrupt");
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, b"{not valid json").expect("write corrupt");

    let store = StorageStore::new();
    store.persist_to(path.clone());
    assert_eq!(store.len("https://www.youtube.com"), 0);

    store
        .set_item("https://www.youtube.com", "k".into(), "v".into())
        .unwrap();
    store.flush();
    let reloaded = StorageStore::new();
    reloaded.persist_to(path.clone());
    assert_eq!(
        reloaded.get_item("https://www.youtube.com", "k").as_deref(),
        Some("v")
    );

    let _ = fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
fn rapid_overwrites_coalesce_and_persist_final_value_after_flush() {
    let path = unique_temp_path("coalesce");
    let _ = fs::remove_file(&path);

    let store = StorageStore::new();
    store.persist_to(path.clone());
    for i in 0..250u32 {
        store
            .set_item("https://example.test", "counter".into(), i.to_string())
            .unwrap();
    }
    store.flush();
    assert!(
        store.disk_write_count() < 250,
        "expected rapid overwrites to coalesce, saw {} writes",
        store.disk_write_count()
    );
    drop(store);

    let reloaded = StorageStore::new();
    reloaded.persist_to(path.clone());
    assert_eq!(
        reloaded
            .get_item("https://example.test", "counter")
            .as_deref(),
        Some("249")
    );
    let _ = fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
fn enforces_per_origin_quota_without_corrupting_existing_entries() {
    let store = StorageStore::with_quota(32);
    store
        .set_item("https://a.test", "k1".into(), "0123456789".into())
        .unwrap();
    // 2 + 10 = 12 bytes used; adding 25 bytes (total 37 > 32) must fail.
    let err = store.set_item("https://a.test", "k2".into(), "x".repeat(23));
    assert_eq!(err, Err(StorageError::QuotaExceeded));
    assert_eq!(store.len("https://a.test"), 1);
    assert_eq!(
        store.get_item("https://a.test", "k1").as_deref(),
        Some("0123456789")
    );

    // Replacing an existing key accounts for its previous size.
    store
        .set_item("https://a.test", "k1".into(), "y".repeat(30))
        .unwrap();

    // A second origin has its own independent 32-byte quota.
    store
        .set_item("https://b.test", "k1".into(), "z".repeat(30))
        .unwrap();
}
