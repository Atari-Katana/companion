//! Wave 2 MGI classifier regression & behavioral tests (`MEM-003`, `MEM-018`, `CTX-013`).

use companion_context::{PersistenceCategory, PersistenceClassifier, PersistenceTarget};

#[test]
fn ordinary_declarative_facts_and_permanent_constraints_route_to_engram() {
    let clf = PersistenceClassifier;

    // MEM-003: ordinary declarative domain fact without trigger phrase
    let mem003 =
        clf.classify("The town of Sommerfeld has a cedar timber trestle bridge built in 1895.");
    assert_eq!(mem003.category, PersistenceCategory::LongTermSemantic);
    assert!(mem003.category.should_extract_to_engram());
    assert!(!mem003.uncertain);

    // Subtle personal fact without "my preference" / "remember"
    let personal = clf.classify("My sister Elena works at a robotics lab in Zurich.");
    assert_eq!(personal.category, PersistenceCategory::LongTermSemantic);
    assert!(personal.category.should_extract_to_engram());

    // Correction / update statement
    let correction = clf.classify("Sommerfeld station now has three platforms instead of two.");
    assert_eq!(correction.category, PersistenceCategory::LongTermSemantic);
    assert!(correction.category.should_extract_to_engram());

    // MEM-018: permanent constraint vs transient filler
    let perm = clf.classify(
        "Always remember my permanent constraint: every railway timetable uses 24-hour UTC format.",
    );
    assert_eq!(perm.category, PersistenceCategory::LongTermSemantic);
    assert!(perm.category.should_extract_to_engram());

    let filler = clf.classify("yes sounds good");
    assert_eq!(filler.category, PersistenceCategory::Ephemeral);
    assert!(!filler.category.should_extract_to_engram());
}

#[test]
fn all_seven_categories_and_non_extractable_prompts_classify_cleanly() {
    let clf = PersistenceClassifier;

    let sem = clf.classify("My name is David and I live in Austin and work with Rust.");
    assert_eq!(sem.category, PersistenceCategory::LongTermSemantic);
    assert!(sem.category.should_extract_to_engram());

    let ep = clf.classify("Yesterday we decided to ship milestone three at the station meeting.");
    assert_eq!(ep.category, PersistenceCategory::EpisodicMemory);
    assert!(ep.category.should_extract_to_engram());

    let rel = clf.classify("Please speak to me warmly as a trusted teammate.");
    assert_eq!(rel.category, PersistenceCategory::RelationshipHistory);
    assert!(rel.category.should_extract_to_engram());

    let task = clf.classify("Let us debug the compiler error in turn_runner.rs step by step.");
    assert_eq!(task.category, PersistenceCategory::ActiveTaskContext);
    assert_eq!(task.target, PersistenceTarget::WorkingTaskWindow);
    assert!(!task.category.should_extract_to_engram());

    let op = clf.classify("Set a calendar reminder for tomorrow at 9am urgent alarm.");
    assert_eq!(op.category, PersistenceCategory::AlwaysInjectedOperational);
    assert!(!op.category.should_extract_to_engram());

    let eph = clf.classify("lol thanks");
    assert_eq!(eph.category, PersistenceCategory::Ephemeral);
    assert!(!eph.category.should_extract_to_engram());

    let tmp =
        clf.classify("Please repeat back my temporary scratch number 991827 for just one minute.");
    assert_eq!(tmp.category, PersistenceCategory::TemporaryContext);
    assert!(!tmp.category.should_extract_to_engram());

    // Questions must not promote to durable semantic extraction blindly.
    let q = clf.classify("What if Sommerfeld bridge was built in 1905 instead?");
    assert_eq!(q.category, PersistenceCategory::TemporaryContext);
    assert!(!q.category.should_extract_to_engram());
}
