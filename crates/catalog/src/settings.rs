//! What a library decides for everyone who opens it: which files are one photo, and which photos are one stack.

use lightcraft_cull::stops::Rules;
use serde::{Deserialize, Serialize};

/// Saved with the library, changed by [`crate::Op::SetLibrarySettings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibrarySettings {
    /// Link supported decisions and file gestures across an exposure.
    /// The derived RAW companion index and presentation are always grouped ([`crate::pairs`]).
    /// Retain the serialized field name for old catalogs and undo records.
    pub pairs: bool,
    /// The same camera pressed again within this many milliseconds is the same stack ([`crate::stops`]).
    pub stack_gap_ms: u32,
}

/// The longest pause a library may take for a burst: a minute.
pub const MAX_STACK_GAP_MS: u32 = 60_000;

impl Default for LibrarySettings {
    fn default() -> Self {
        // Legacy omission preserves exact-file action scope. A new journal links gestures explicitly.
        LibrarySettings { pairs: false, stack_gap_ms: u32::try_from(Rules::default().gap_ms).unwrap_or(MAX_STACK_GAP_MS) }
    }
}

impl LibrarySettings {
    /// Whether these are the settings a library starts with: such a library saves none.
    pub(crate) fn is_default(&self) -> bool {
        *self == LibrarySettings::default()
    }

    /// The rules the library's stops are made by.
    pub(crate) fn stop_rules(&self) -> Rules {
        let rules = Rules::default();
        let gap_ms = i64::from(self.stack_gap_ms.min(MAX_STACK_GAP_MS));
        // (a stack may always pause for as long as two photos of it may be apart)
        Rules { gap_ms, max_gap_ms: rules.max_gap_ms.max(gap_ms), ..rules }
    }
}
