//! Pre-fix reproduction tests for Wave 2B (`ISS-018` & `ISS-019` in `companion-library`).

use std::fs;

use companion_core::{EventBus, LibraryFileStatus, PersonaId};
use companion_library::{LibraryError, LibraryService};
use companion_memory::EngramMemoryService;
use companion_progress::ProgressService;
use companion_storage::{ChatRepository, Database};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use tempfile::tempdir;

async fn setup_library() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    Database,
    EngramMemoryService,
    ProgressService,
    LibraryService,
) {
    let tmp = tempdir().expect("tempdir");
    let lib_dir = tmp.path().join("library");
    fs::create_dir_all(&lib_dir).expect("mkdir library");
    let db = Database::open_in_memory().await.expect("open db");
    let bus = EventBus::new(64);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("open memory");
    let prog = ProgressService::new(500, bus.clone());
    let svc = LibraryService::new(lib_dir.clone(), &db, mem.clone(), prog.clone(), bus);
    (tmp, lib_dir, db, mem, prog, svc)
}

#[tokio::test]
async fn repro_iss018_unchanged_new_file_not_reannounced_on_subsequent_scans() {
    let (_tmp, lib_dir, _db, _mem, _prog, svc) = setup_library().await;
    fs::write(lib_dir.join("notes.md"), "Stable note content.").expect("write");

    assert!(svc.scan_once().await.expect("scan 1").is_empty());
    let scan2 = svc.scan_once().await.expect("scan 2");
    assert_eq!(scan2.len(), 1);
    assert_eq!(scan2[0].status, LibraryFileStatus::New);

    let scan3 = svc.scan_once().await.expect("scan 3");
    assert!(
        scan3.is_empty(),
        "unchanged New file was re-announced on scan #3: {:?}",
        scan3.iter().map(|f| &f.rel_path).collect::<Vec<_>>()
    );

    let scan4 = svc.scan_once().await.expect("scan 4");
    assert!(
        scan4.is_empty(),
        "unchanged New file was re-announced on scan #4: {:?}",
        scan4.iter().map(|f| &f.rel_path).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn repro_iss018_deleted_file_reconciled_from_list_files_after_scan() {
    let (_tmp, lib_dir, _db, _mem, _prog, svc) = setup_library().await;
    let file_path = lib_dir.join("ephemeral.md");
    fs::write(&file_path, "Temporary library file.").expect("write");

    assert!(svc.scan_once().await.expect("scan 1").is_empty());
    assert_eq!(svc.scan_once().await.expect("scan 2").len(), 1);
    assert_eq!(svc.list_files(None).await.expect("list").len(), 1);

    fs::remove_file(&file_path).expect("remove file");
    let _ = svc.scan_once().await.expect("scan after delete");

    let remaining = svc.list_files(None).await.expect("list after delete");
    assert!(
        remaining.is_empty(),
        "deleted file remained in list_files after scan_once: {:?}",
        remaining.iter().map(|f| &f.rel_path).collect::<Vec<_>>()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn repro_iss018_broken_symlink_does_not_abort_scan_of_valid_files() {
    let (_tmp, lib_dir, _db, _mem, _prog, svc) = setup_library().await;
    fs::write(lib_dir.join("valid.md"), "Valid library markdown.").expect("write valid");
    std::os::unix::fs::symlink(lib_dir.join("missing_target.md"), lib_dir.join("broken.md"))
        .expect("create broken symlink");

    let scan1 = svc
        .scan_once()
        .await
        .expect("scan #1 must not abort on broken symlink");
    assert!(scan1.is_empty());

    let scan2 = svc
        .scan_once()
        .await
        .expect("scan #2 must not abort on broken symlink");
    assert_eq!(
        scan2.len(),
        1,
        "valid.md must still be discovered despite broken symlink"
    );
    assert_eq!(scan2[0].rel_path, "valid.md");
}

#[cfg(unix)]
#[tokio::test]
async fn repro_iss018_unreadable_subdir_does_not_abort_scan_of_valid_files() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePerm(std::path::PathBuf);
    impl Drop for RestorePerm {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let (_tmp, lib_dir, _db, _mem, _prog, svc) = setup_library().await;
    fs::write(lib_dir.join("valid.md"), "Valid library markdown.").expect("write valid");
    let locked = lib_dir.join("locked_dir");
    fs::create_dir_all(&locked).expect("mkdir locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let _guard = RestorePerm(locked);

    assert!(
        svc.scan_once()
            .await
            .expect("scan #1 must isolate unreadable dir")
            .is_empty()
    );
    let scan2 = svc
        .scan_once()
        .await
        .expect("scan #2 must isolate unreadable dir");
    assert_eq!(scan2.len(), 1);
    assert_eq!(scan2[0].rel_path, "valid.md");
}

#[tokio::test]
async fn repro_iss019_ingested_library_recalled_across_personas() {
    let (_tmp, lib_dir, db, mem, _prog, svc) = setup_library().await;
    let chat = ChatRepository::new(db.clone());
    let persona_a = chat.ensure_default_persona().await.expect("persona A");
    let persona_b = PersonaId::new();

    fs::write(
        lib_dir.join("guide.md"),
        "Quantum calibration constant OMEGA_774 is documented in this shared library guide.",
    )
    .expect("write guide");

    assert!(svc.scan_once().await.expect("scan 1").is_empty());
    let ready = svc.scan_once().await.expect("scan 2");
    assert_eq!(ready.len(), 1);

    let chunks = svc
        .ingest_file(ready[0].id, persona_a, false)
        .await
        .expect("ingest under persona A");
    assert!(chunks >= 1);

    let hits_b = svc
        .search_library(persona_b, "OMEGA_774", 5)
        .await
        .expect("search under persona B");
    assert!(
        hits_b.iter().any(|h| h.text.contains("OMEGA_774")),
        "Persona B received 0 search_library hits for shared library file ingested under Persona A"
    );

    let recalled_b = mem
        .recall_for_turn(persona_b, "OMEGA_774", 5)
        .await
        .expect("recall_for_turn under persona B");
    assert!(
        recalled_b.iter().any(|f| f.text.contains("OMEGA_774")),
        "Persona B received 0 recall_for_turn hits for shared library file ingested under Persona A"
    );
}

#[tokio::test]
async fn repro_iss019_reingesting_modified_file_removes_stale_chunks() {
    let (_tmp, lib_dir, db, _mem, _prog, svc) = setup_library().await;
    let chat = ChatRepository::new(db.clone());
    let persona_a = chat.ensure_default_persona().await.expect("persona A");
    let doc_path = lib_dir.join("spec.md");

    fs::write(
        &doc_path,
        "OLD_UNIQUE_MARKER_111 baseline calibration constant alpha.",
    )
    .expect("write v1");
    assert!(svc.scan_once().await.expect("scan 1").is_empty());
    let ready1 = svc.scan_once().await.expect("scan 2");
    assert_eq!(ready1.len(), 1);
    let file_id = ready1[0].id;
    svc.ingest_file(file_id, persona_a, false)
        .await
        .expect("ingest v1");

    // Modify file with new size and content.
    fs::write(
        &doc_path,
        "NEW_UNIQUE_MARKER_222 revised calibration constant beta with expanded specification prose.",
    )
    .expect("write v2");
    assert!(svc.scan_once().await.expect("scan 3").is_empty());
    let ready2 = svc.scan_once().await.expect("scan 4");
    assert_eq!(ready2.len(), 1);
    svc.ingest_file(ready2[0].id, persona_a, false)
        .await
        .expect("ingest v2");

    let new_hits = svc
        .search_library(persona_a, "NEW_UNIQUE_MARKER_222", 5)
        .await
        .expect("search new");
    assert!(
        new_hits
            .iter()
            .any(|h| h.text.contains("NEW_UNIQUE_MARKER_222"))
    );

    let stale_hits = svc
        .search_library(persona_a, "OLD_UNIQUE_MARKER_111", 5)
        .await
        .expect("search stale");
    assert!(
        stale_hits
            .iter()
            .all(|h| !h.text.contains("OLD_UNIQUE_MARKER_111")),
        "re-ingesting modified file left stale duplicate chunk(s) in memory: {:?}",
        stale_hits.iter().map(|h| &h.text).collect::<Vec<_>>()
    );
}

fn write_pdf_pages(path: &std::path::Path, page_streams: &[Vec<u8>]) {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let mut kids = Vec::new();
    for raw in page_streams {
        let content_id = doc.add_object(Stream::new(dictionary! {}, raw.clone()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Contents" => content_id,
            "Resources" => resources_id,
        });
        kids.push(page_id.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_streams.len() as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog_id);
    doc.save(path).expect("save pdf");
}

fn encode_pdf_text_page(text: &str) -> Vec<u8> {
    Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new("Td", vec![50.into(), 700.into()]),
            Operation::new("Tj", vec![Object::string_literal(text)]),
            Operation::new("ET", vec![]),
        ],
    }
    .encode()
    .expect("encode")
}

#[tokio::test]
async fn accept_iss018_pdf_corrupt_page_tolerance_and_cumulative_16mib_cap() {
    let (_tmp, lib_dir, db, _mem, _prog, svc) = setup_library().await;
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("persona");

    // 1. Single corrupt page tolerated while valid page extracts cleanly.
    let valid_page = encode_pdf_text_page("VALID_PAGE_ONE_MARKER");
    let corrupt_page = b"\xFF\xFE\x00 invalid_binary_pdf_stream".to_vec();
    write_pdf_pages(&lib_dir.join("partial.pdf"), &[valid_page, corrupt_page]);

    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready = svc.scan_once().await.unwrap();
    let partial = ready.iter().find(|f| f.rel_path == "partial.pdf").unwrap();
    let chunks = svc
        .ingest_file(partial.id, pid, false)
        .await
        .expect("partial pdf ok");
    assert!(chunks >= 1);
    let hits = svc
        .search_library(pid, "VALID_PAGE_ONE_MARKER", 5)
        .await
        .unwrap();
    assert!(!hits.is_empty());

    // 2. Cumulative 16 MiB PDF cap truncates extraction after hitting 16 MiB across pages.
    let big_page = encode_pdf_text_page(&"A".repeat(4 * 1024 * 1024));
    let marker_after_cap = encode_pdf_text_page("ZEBRA_CAP_EXCEEDED_SENTINEL");
    write_pdf_pages(
        &lib_dir.join("capped.pdf"),
        &[
            big_page.clone(),
            big_page.clone(),
            big_page.clone(),
            big_page,
            marker_after_cap,
        ],
    );
    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready2 = svc.scan_once().await.unwrap();
    let capped = ready2.iter().find(|f| f.rel_path == "capped.pdf").unwrap();
    let cap_chunks = svc
        .ingest_file(capped.id, pid, false)
        .await
        .expect("capped pdf ok");
    assert!(cap_chunks > 0);
    let late_hits = svc
        .search_library(pid, "ZEBRA_CAP_EXCEEDED_SENTINEL", 5)
        .await
        .unwrap();
    assert!(
        late_hits
            .iter()
            .all(|h| !h.text.contains("ZEBRA_CAP_EXCEEDED_SENTINEL")),
        "pages beyond 16 MiB cap must not be extracted: {late_hits:?}"
    );
}

#[tokio::test]
async fn accept_iss019_ingest_failure_and_cancel_rollback_preserve_clean_state() {
    let (_tmp, lib_dir, db, mem, prog, svc) = setup_library().await;
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("persona");

    // 1. Re-ingest failure preserves prior chunks cleanly.
    let doc_path = lib_dir.join("stable.md");
    fs::write(&doc_path, "PRIOR_VALID_MARKER_KEEP_ME").expect("write");
    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready = svc.scan_once().await.unwrap();
    svc.ingest_file(ready[0].id, pid, false)
        .await
        .expect("v1 ingest");

    fs::write(&doc_path, "   \n  ").expect("write empty");
    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready_empty = svc.scan_once().await.unwrap();
    assert!(
        svc.ingest_file(ready_empty[0].id, pid, false)
            .await
            .is_err()
    );
    let kept = svc
        .search_library(pid, "PRIOR_VALID_MARKER_KEEP_ME", 5)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);

    // 2. Cancellation mid-ingest rolls back partial chunks.
    let mut prose = String::new();
    for i in 0..400 {
        prose.push_str(&format!(
            "Paragraph {i} contains cancel rollback marker CANCEL_TOKEN_{i}.\n\n"
        ));
    }
    fs::write(lib_dir.join("large_cancel.txt"), prose).expect("write large");
    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready_big = svc.scan_once().await.unwrap();
    let big_id = ready_big
        .iter()
        .find(|f| f.rel_path == "large_cancel.txt")
        .unwrap()
        .id;

    let svc_c = svc.clone();
    let handle = tokio::spawn(async move { svc_c.ingest_file(big_id, pid, false).await });
    let snap_rx = prog.subscribe();
    let mut cancelled = false;
    for _ in 0..200 {
        let snap = snap_rx.borrow().clone();
        if let Some(op) = snap.active.first() {
            assert!(op.cancellable);
            cancelled = prog.cancel(op.id);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let res = handle.await.expect("join");
    assert!(
        cancelled && res.is_err(),
        "expected active ingest to be cancelled"
    );
    assert!(
        mem.list_library_chunk_ids("large_cancel.txt")
            .await
            .unwrap()
            .is_empty(),
        "cancelled ingestion must roll back all partial chunks"
    );
}

#[tokio::test]
async fn accept_iss018_declined_override_and_new_file_touch_dedup() {
    let (_tmp, lib_dir, db, _mem, _prog, svc) = setup_library().await;
    let chat = ChatRepository::new(db.clone());
    let pid = chat.ensure_default_persona().await.expect("persona");
    let doc_path = lib_dir.join("override_me.md");
    fs::write(&doc_path, "OVERRIDE_CONTENT_TOKEN_777").expect("write");

    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready = svc.scan_once().await.unwrap();
    let fid = ready[0].id;

    // Touch New file (update mtime without changing content) -> must NOT re-announce endlessly.
    let touched = fs::File::options().write(true).open(&doc_path).unwrap();
    touched
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    drop(touched);
    for _ in 0..4 {
        assert!(svc.scan_once().await.unwrap().is_empty());
    }

    // Decline, verify blocked without override, then succeed with allow_declined_override = true.
    svc.decline_file(fid).await.expect("decline");
    let err = svc
        .ingest_file(fid, pid, false)
        .await
        .expect_err("must block without override");
    assert!(matches!(err, LibraryError::DeclinedBlocked(_)));

    let chunks = svc.ingest_file(fid, pid, true).await.expect("override ok");
    assert!(chunks >= 1);
    let rec = svc.file_status("override_me.md").await.unwrap().unwrap();
    assert_eq!(rec.status, LibraryFileStatus::Ingested);
    assert!(rec.declined_at.is_none());
    let hits = svc
        .search_library(pid, "OVERRIDE_CONTENT_TOKEN_777", 5)
        .await
        .unwrap();
    assert!(!hits.is_empty());
}
