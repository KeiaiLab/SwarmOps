//! Store layout: where each piece of a store lives, and the native-filesystem check.

use std::path::Path;

use swarmops_core::{ObjectKind, hash_object};
use swarmops_store::{Layout, StoreFormat, is_native_linux_fs};

#[test]
fn layout_paths_follow_the_store_spec() {
    let layout = Layout::new("/srv/store");
    assert_eq!(layout.root(), "/srv/store");
    assert_eq!(layout.format_file(), Path::new("/srv/store/FORMAT"));
    assert_eq!(layout.repo_file(), Path::new("/srv/store/REPO"));
    assert_eq!(layout.meta_dir(), Path::new("/srv/store/meta"));
    assert_eq!(
        layout.meta_path("index/v1"),
        Path::new("/srv/store/meta/index/v1")
    );
    assert_eq!(layout.meta_lock(), Path::new("/srv/store/meta/lock"));
    assert_eq!(
        layout.journal_log(),
        Path::new("/srv/store/meta/journal.log")
    );
    assert_eq!(
        layout.journal_off(),
        Path::new("/srv/store/meta/journal.off")
    );
    assert_eq!(
        layout.journal_ckpt(),
        Path::new("/srv/store/meta/journal.ckpt")
    );
    assert_eq!(layout.objects_dir(), Path::new("/srv/store/objects"));
    assert_eq!(layout.objects_tmp(), Path::new("/srv/store/objects/tmp"));

    let id = hash_object(ObjectKind::Blob, b"x");
    let hex = id.to_hex();
    let expected = format!("/srv/store/objects/{}/{}", &hex[..2], &hex[2..]);
    assert_eq!(layout.object_path(id), Path::new(expected.as_str()));
}

#[test]
fn mnt_paths_are_not_native_linux_fs() {
    for windows_drive in ["/mnt/c", "/mnt/c/Users/me/store", "/mnt/d/repos"] {
        assert!(
            !is_native_linux_fs(Path::new(windows_drive)),
            "{windows_drive}"
        );
    }
    for native in [
        "/home/me/.local/state/swarmops/repos/r",
        "/tmp/store",
        "/mnt",
        "/mntx/store",
        "/srv/mnt/c",
    ] {
        assert!(is_native_linux_fs(Path::new(native)), "{native}");
    }
}

/// The files that differ between the formats are named by the layout's format: FORMAT 1's are
/// as they always were, and `Layout::new` is FORMAT 1; FORMAT 2's have names of their own.
#[test]
fn layout_names_files_per_format() {
    let v1 = Layout::new("/srv/store");
    assert_eq!(v1.format(), StoreFormat::V1);
    assert_eq!(v1, Layout::with_format("/srv/store", StoreFormat::V1));
    assert_eq!(v1.journal_log(), Path::new("/srv/store/meta/journal.log"));
    assert_eq!(v1.journal_off(), Path::new("/srv/store/meta/journal.off"));
    assert_eq!(v1.journal_ckpt(), Path::new("/srv/store/meta/journal.ckpt"));
    assert_eq!(v1.refs_dir(), Path::new("/srv/store/meta/refs"));

    let v2 = Layout::with_format("/srv/store", StoreFormat::V2);
    assert_eq!(v2.format(), StoreFormat::V2);
    assert_eq!(v2.journal_log(), Path::new("/srv/store/meta/journal2.log"));
    assert_eq!(v2.journal_off(), Path::new("/srv/store/meta/journal2.off"));
    assert_eq!(
        v2.journal_ckpt(),
        Path::new("/srv/store/meta/journal2.ckpt")
    );
    assert_eq!(v2.refs_dir(), Path::new("/srv/store/meta/refs2"));

    // Everything else is where FORMAT 1 has it.
    for (a, b) in [
        (v1.format_file(), v2.format_file()),
        (v1.meta_lock(), v2.meta_lock()),
        (v1.derived_dir(), v2.derived_dir()),
        (v1.external_ids_dir(), v2.external_ids_dir()),
        (v1.objects_tmp(), v2.objects_tmp()),
    ] {
        assert_eq!(a, b);
    }
}

/// FORMAT 3 shares FORMAT 2's journal log, offsets and ref files, and names a checkpoint and
/// the run, feature and fact files of its own (the FORMAT 3 design §2.1); the write queue's
/// directory is the same in every format.
#[test]
fn layout_v3_names_journal2_and_journal3_ckpt() {
    let v2 = Layout::with_format("/srv/store", StoreFormat::V2);
    let v3 = Layout::with_format("/srv/store", StoreFormat::V3);
    assert_eq!(v3.format(), StoreFormat::V3);
    assert_eq!(v3.journal_log(), Path::new("/srv/store/meta/journal2.log"));
    assert_eq!(v3.journal_off(), Path::new("/srv/store/meta/journal2.off"));
    assert_eq!(
        v3.journal_ckpt(),
        Path::new("/srv/store/meta/journal3.ckpt")
    );
    assert_eq!(v3.refs_dir(), Path::new("/srv/store/meta/refs2"));
    assert_eq!(v3.views_dir(), Path::new("/srv/store/meta/sorted3"));
    assert_eq!(v3.views_lock(), Path::new("/srv/store/meta/views.lock"));
    assert_eq!(v3.features_file(), Path::new("/srv/store/meta/features"));
    assert_eq!(v3.facts_col(), Path::new("/srv/store/meta/idx/facts.col"));
    assert_ne!(v3.journal_ckpt(), v2.journal_ckpt());

    // The queue's directory, and everything else, is where FORMAT 2 has it.
    for (a, b) in [
        (v2.queue_dir(), v3.queue_dir()),
        (v2.format_file(), v3.format_file()),
        (v2.meta_lock(), v3.meta_lock()),
        (v2.derived_dir(), v3.derived_dir()),
        (v2.objects_tmp(), v3.objects_tmp()),
    ] {
        assert_eq!(a, b);
    }
    assert_eq!(v3.queue_dir(), Path::new("/srv/store/meta/queue"));
}
