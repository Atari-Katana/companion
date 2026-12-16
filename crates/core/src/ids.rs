//! Typed identifier newtypes shared across `companion`.
//!
//! 1. Responsibility: Defines strongly typed UUID wrappers for every domain entity.
//! 2. Why it exists: Prevents accidental mixing of IDs across personas, conversations, tasks, and beacons.
//! 3. Architectural boundaries: Pure domain value types; no I/O or database driver awareness.
//! 4. Dependencies: `uuid`, `serde`, `std::fmt`.
//! 5. Relationships: Used across `storage`, `engine`, `progress`, `ui`, and future Phase 2-6 crates.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! define_uuid_id {
    ($name:ident, $doc:literal, $generator:ident) => {
        #[doc = $doc]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// Creates a new unique identifier.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::$generator())
            }

            /// Wraps an existing [`Uuid`].
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// Returns the underlying [`Uuid`].
            #[must_use]
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self(Uuid::parse_str(s)?))
            }
        }
    };
}

define_uuid_id!(
    PersonaId,
    "Unique identifier for a persona profile.",
    new_v4
);
define_uuid_id!(
    ConversationId,
    "Unique identifier for a conversation thread.",
    now_v7
);
define_uuid_id!(
    MessageId,
    "Time-ordered unique identifier for a chat message.",
    now_v7
);
define_uuid_id!(
    TurnId,
    "Time-ordered unique identifier for a single assistant generation turn.",
    now_v7
);
define_uuid_id!(
    OperationId,
    "Unique identifier for a tracked progress operation.",
    now_v7
);
define_uuid_id!(TaskId, "Unique identifier for a user task.", now_v7);
define_uuid_id!(EventId, "Unique identifier for a calendar event.", now_v7);
define_uuid_id!(
    RoutineId,
    "Unique identifier for a recurring routine.",
    now_v7
);
define_uuid_id!(
    BeaconId,
    "Time-ordered UUIDv7 identifier for an Attention Beacon.",
    now_v7
);
define_uuid_id!(
    LibraryFileId,
    "Unique identifier for an indexed personal library file.",
    now_v7
);
define_uuid_id!(
    ToolExecutionId,
    "Unique identifier for a Rig tool execution record.",
    now_v7
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuidv7_beacons_and_messages_are_monotonic_and_parseable() {
        let a = BeaconId::new();
        let b = BeaconId::new();
        assert_ne!(a, b);
        assert!(a.as_uuid().get_version_num() == 7);
        let parsed: BeaconId = a.to_string().parse().expect("valid uuid");
        assert_eq!(a, parsed);

        let m1 = MessageId::new();
        let m2 = MessageId::new();
        assert!(m1 <= m2);
    }
}
