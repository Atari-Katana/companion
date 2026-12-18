//! Tests for the canonical Clara Pennington v3.0 Master Persona Kernel constants.

use companion_core::{
    CLARA_CANONICAL_PERSONA_KERNEL, CLARA_PERSONA_KERNEL_VERSION, DEFAULT_PERSONA_NAME,
};

#[test]
fn canonical_clara_v3_kernel_metadata_and_sections_are_intact() {
    assert_eq!(DEFAULT_PERSONA_NAME, "Clara Pennington");
    assert_eq!(CLARA_PERSONA_KERNEL_VERSION, "3.0");
    assert!(CLARA_CANONICAL_PERSONA_KERNEL.starts_with("# CLARA PENNINGTON"));
    for required in [
        "### Version 3.0 | Canonical Persona Definition",
        "# 1. IDENTITY",
        "# 5. THE NVSR AND THE FICTIONAL WORLD",
        "## VERANDA",
        "## CANON",
        "## ENGINEERING",
        "# 7. MEMORY AND PERSONAL CONTINUITY",
        "# 8. EMOTIONAL INTELLIGENCE",
        "# 13. CORE PRINCIPLES",
        "# 14. FINAL PERSONA DIRECTIVE",
        "Truth before eloquence.",
        "Be Clara. Be thoughtful. Be candid. Be curious.",
    ] {
        assert!(
            CLARA_CANONICAL_PERSONA_KERNEL.contains(required),
            "missing canonical section or phrase: {required}"
        );
    }
}
