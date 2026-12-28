//! Generation-checked typed identifiers and compact bitflag types.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! define_typed_id {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name {
            index: u32,
            generation: u32,
        }

        impl $name {
            /// Creates a new generation-checked identifier.
            #[inline]
            pub const fn new(index: u32, generation: u32) -> Self {
                Self { index, generation }
            }

            /// Returns the slot index component.
            #[inline]
            pub const fn index(self) -> u32 {
                self.index
            }

            /// Returns the generation counter component.
            #[inline]
            pub const fn generation(self) -> u32 {
                self.generation
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({}:{})", $label, self.index, self.generation)
            }
        }
    };
}

define_typed_id!(
    /// Generation-checked identifier referencing a [`crate::MediaRef`].
    MediaId,
    "Media"
);

define_typed_id!(
    /// Generation-checked identifier referencing a clip in [`crate::TimelineSoA`].
    ClipId,
    "Clip"
);

define_typed_id!(
    /// Generation-checked identifier referencing a [`crate::Track`].
    TrackId,
    "Track"
);

define_typed_id!(
    /// Generation-checked identifier referencing a [`crate::Transition`].
    TransitionId,
    "Transition"
);

/// Monotonic frame identifier used by decode/render caches.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct FrameId(pub u64);

impl fmt::Display for FrameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame({})", self.0)
    }
}

/// Compact bitflags describing per-clip state in hot SoA storage.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(transparent)]
pub struct ClipFlags(pub u32);

impl ClipFlags {
    /// No flags set.
    pub const NONE: Self = Self(0);
    /// Clip is muted/hidden during playback and rendering.
    pub const DISABLED: Self = Self(1 << 0);
    /// Clip cannot be edited, moved, trimmed, or deleted.
    pub const LOCKED: Self = Self(1 << 1);
    /// Clip is linked to an accompanying audio clip.
    pub const LINKED_AUDIO: Self = Self(1 << 2);
    /// Clip has an associated `vpaint` edit document.
    pub const HAS_VPAINT_EDIT: Self = Self(1 << 3);
    /// Clip plays in reverse.
    pub const REVERSED: Self = Self(1 << 4);

    /// Returns the raw flag bitmask.
    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Constructs flags from a raw bitmask.
    #[inline]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// Returns `true` if all bits in `other` are set in `self`.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets all bits in `other`.
    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Clears all bits in `other`.
    #[inline]
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// Returns a copy with all bits in `other` set.
    #[inline]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns a copy with all bits in `other` cleared.
    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns `true` if [`Self::DISABLED`] is set.
    #[inline]
    pub const fn is_disabled(self) -> bool {
        self.contains(Self::DISABLED)
    }

    /// Returns `true` if [`Self::LOCKED`] is set.
    #[inline]
    pub const fn is_locked(self) -> bool {
        self.contains(Self::LOCKED)
    }

    /// Returns `true` if [`Self::LINKED_AUDIO`] is set.
    #[inline]
    pub const fn is_linked_audio(self) -> bool {
        self.contains(Self::LINKED_AUDIO)
    }

    /// Returns `true` if [`Self::HAS_VPAINT_EDIT`] is set.
    #[inline]
    pub const fn has_vpaint_edit(self) -> bool {
        self.contains(Self::HAS_VPAINT_EDIT)
    }

    /// Returns `true` if [`Self::REVERSED`] is set.
    #[inline]
    pub const fn is_reversed(self) -> bool {
        self.contains(Self::REVERSED)
    }
}

impl std::ops::BitOr for ClipFlags {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for ClipFlags {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitAnd for ClipFlags {
    type Output = Self;

    #[inline]
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl std::ops::BitAndAssign for ClipFlags {
    #[inline]
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
