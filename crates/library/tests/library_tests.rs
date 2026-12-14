//! Integration tests for stability-gated scanning, permanent decline lock, and `.txt`/`.md`/`.pdf` ingestion.

use std::fs;

use dreadnought_core::{EventBus, LibraryFileStatus};
use dreadnought_library::{LibraryError, LibraryService};
use dreadnought_memory::EngramMemoryService;
use dreadnought_progress::ProgressService;
use dreadnought_storage::{ChatRepository, Database};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use tempfile::tempdir;

fn write_test_pdf(path: &std::path::Path, text: &str) {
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
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
            Operation::new("Td", vec![50.into(), 700.into()]),
            Operation::new("Tj", vec![Object::string_literal(text)]),
            Operation::new("ET", vec![]),
        ],
    };
    let content_id = doc.add_object(Stream::new(
        dictionary! {},
        content.encode().expect("encode"),
    ));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Contents" => content_id,
        "Resources" => resources_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    doc.save(path).expect("save pdf");
}

#[tokio::test]
async fn stability_gate_permanent_decline_and_multiformat_ingestion_work() {
    let tmp = tempdir().expect("tmp");
    let lib_dir = tmp.path().join("library");
    fs::create_dir_all(&lib_dir).expect("mkdir");
    let db_path = tmp.path().join("lib_test.db");

    fs::write(
        lib_dir.join("notes.md"),
        "# Dreadnought Specs\n\nQuantum telemetry identifier ZETA_991 lives in local library notes.\n",
    )
    .expect("write md");
    fs::write(
        lib_dir.join("decline_me.txt"),
        "Ignore this temporary scratchpad.",
    )
    .expect("write txt");
    write_test_pdf(&lib_dir.join("manual.pdf"), "PDF_MARKER_ALPHA");

    let (persona_id, declined_id) =
        {
            let db = Database::open(&db_path, 3000).await.expect("db");
            let chat = ChatRepository::new(db.clone());
            let pid = chat.ensure_default_persona().await.expect("persona");
            let bus = EventBus::new(32);
            let mem = EngramMemoryService::open(&db, bus.clone())
                .await
                .expect("mem");
            let prog = ProgressService::new(500, bus.clone());
            let svc = LibraryService::new(lib_dir.clone(), &db, mem, prog, bus);

            // Scan 1 observes metadata only -> should NOT prompt yet (stability gate requires 2 ticks).
            let first = svc.scan_once().await.expect("scan 1");
            assert!(
                first.is_empty(),
                "stability gate must require 2 consecutive identical scans"
            );

            // Scan 2 confirms unchanged size/mtime -> computes hashes & surfaces 3 promptable files.
            let second = svc.scan_once().await.expect("scan 2");
            assert_eq!(second.len(), 3);

            let notes = second.iter().find(|f| f.rel_path == "notes.md").unwrap();
            let pdf = second.iter().find(|f| f.rel_path == "manual.pdf").unwrap();
            let decline = second
                .iter()
                .find(|f| f.rel_path == "decline_me.txt")
                .unwrap();

            // Decline one permanently, defer & ingest others.
            svc.decline_file(decline.id).await.expect("decline");
            let err = svc
                .ingest_file(decline.id, pid, false)
                .await
                .expect_err("declined file cannot be auto-ingested");
            assert!(matches!(err, LibraryError::DeclinedBlocked(_)));

            let md_chunks = svc
                .ingest_file(notes.id, pid, false)
                .await
                .expect("ingest md");
            assert!(md_chunks >= 1);
            let pdf_chunks = svc
                .ingest_file(pdf.id, pid, false)
                .await
                .expect("ingest pdf");
            assert!(pdf_chunks >= 1);

            let hits = svc
                .search_library(pid, "ZETA_991", 5)
                .await
                .expect("search md");
            assert!(hits.iter().any(
                |h| h.text.contains("ZETA_991") && h.provenance.starts_with("library:notes.md")
            ));

            let pdf_hits = svc
                .search_library(pid, "PDF_MARKER_ALPHA", 5)
                .await
                .expect("search pdf");
            assert!(
                pdf_hits
                    .iter()
                    .any(|h| h.provenance.starts_with("library:manual.pdf"))
            );

            // Verify declined file is not surfaced on another scan even if touched/modified.
            let scan_after_decline = svc.scan_once().await.expect("scan 3");
            assert!(scan_after_decline.is_empty());

            let declined_rec = svc
                .file_status("decline_me.txt")
                .await
                .expect("status")
                .expect("record exists");
            assert_eq!(declined_rec.status, LibraryFileStatus::Declined);
            assert!(declined_rec.declined_at.is_some());

            db.close().await;
            (pid, decline.id)
        };

    // Reopen across simulated app restart and verify decline lock + indexed facts survived.
    let db2 = Database::open(&db_path, 3000).await.expect("db2");
    let bus2 = EventBus::new(32);
    let mem2 = EngramMemoryService::open(&db2, bus2.clone())
        .await
        .expect("mem2");
    let prog2 = ProgressService::new(500, bus2.clone());
    let svc2 = LibraryService::new(lib_dir.clone(), &db2, mem2, prog2, bus2);

    assert!(svc2.scan_once().await.expect("scan 4").is_empty());
    assert!(svc2.scan_once().await.expect("scan 5").is_empty());
    assert!(
        svc2.ingest_file(declined_id, persona_id, false)
            .await
            .is_err()
    );
    assert!(
        !svc2
            .search_library(persona_id, "ZETA_991", 5)
            .await
            .unwrap()
            .is_empty()
    );
    db2.close().await;
}

#[tokio::test]
async fn concurrent_scan_cannot_clobber_declined_file() {
    let tmp = tempdir().expect("tmp");
    let lib_dir = tmp.path().join("library");
    fs::create_dir_all(&lib_dir).expect("mkdir");
    fs::write(lib_dir.join("race.md"), "Race test file").expect("write");

    let db = Database::open_in_memory().await.expect("db");
    let bus = EventBus::new(32);
    let mem = EngramMemoryService::open(&db, bus.clone())
        .await
        .expect("mem");
    let prog = ProgressService::new(500, bus.clone());
    let svc = LibraryService::new(lib_dir, &db, mem, prog, bus);

    assert!(svc.scan_once().await.unwrap().is_empty());
    let ready = svc.scan_once().await.unwrap();
    assert_eq!(ready.len(), 1);
    let fid = ready[0].id;

    // Interleave multiple concurrent scans with decline_file.
    let (r1, r2, dec) = tokio::join!(svc.scan_once(), svc.scan_once(), svc.decline_file(fid));
    assert!(r1.is_ok());
    assert!(r2.is_ok());
    assert!(dec.is_ok());

    let rec = svc.file_status("race.md").await.unwrap().unwrap();
    assert_eq!(rec.status, LibraryFileStatus::Declined);
    assert!(rec.declined_at.is_some());
}
