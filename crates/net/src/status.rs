//! DIMSE status codes.

use std::fmt;

/// A DIMSE status code (0000,0900).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Status(pub u16);

/// Class of a [`Status`], see PS3.7 Annex C.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusClass {
    Success,
    Pending,
    Cancel,
    Warning,
    Failure,
}

impl Status {
    pub const SUCCESS: Self = Self(0x0000);
    pub const PROCESSING_FAILURE: Self = Self(0x0110);
    pub const INVALID_SOP_INSTANCE: Self = Self(0x0117);
    pub const SOP_CLASS_NOT_SUPPORTED: Self = Self(0x0122);
    pub const NOT_AUTHORIZED: Self = Self(0x0124);
    pub const UNRECOGNIZED_OPERATION: Self = Self(0x0211);
    pub const OUT_OF_RESOURCES: Self = Self(0xA700);
    /// C-MOVE and C-GET: unable to calculate the number of matches.
    pub const CANNOT_COUNT_MATCHES: Self = Self(0xA701);
    /// C-MOVE and C-GET: unable to perform sub-operations.
    pub const CANNOT_PERFORM_SUBOPERATIONS: Self = Self(0xA702);
    pub const MOVE_DESTINATION_UNKNOWN: Self = Self(0xA801);
    /// C-STORE: data set does not match SOP class.
    /// Query/Retrieve: identifier does not match SOP class.
    pub const DATASET_MISMATCH: Self = Self(0xA900);
    /// C-STORE: elements discarded or coerced; C-MOVE and C-GET: some
    /// sub-operations failed.
    pub const WARNING: Self = Self(0xB000);
    pub const CANNOT_UNDERSTAND: Self = Self(0xC000);
    pub const CANCEL: Self = Self(0xFE00);
    pub const PENDING: Self = Self(0xFF00);
    /// Pending, but some optional keys were not supported for matching.
    pub const PENDING_UNSUPPORTED_KEYS: Self = Self(0xFF01);

    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn class(self) -> StatusClass {
        match self.0 {
            0x0000 => StatusClass::Success,
            0xFF00 | 0xFF01 => StatusClass::Pending,
            0xFE00 => StatusClass::Cancel,
            0x0001 | 0x0107 | 0x0116 | 0xB000..=0xBFFF => StatusClass::Warning,
            _ => StatusClass::Failure,
        }
    }

    /// Whether the operation took effect: success or warning.
    pub const fn is_accepted(self) -> bool {
        matches!(self.class(), StatusClass::Success | StatusClass::Warning)
    }

    pub const fn is_pending(self) -> bool {
        matches!(self.class(), StatusClass::Pending)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} (0x{:04X})", self.class(), self.0)
    }
}

impl fmt::Debug for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Status(0x{:04X})", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        assert_eq!(Status(0).class(), StatusClass::Success);
        assert_eq!(Status(0xB007).class(), StatusClass::Warning);
        assert_eq!(Status(0xFF01).class(), StatusClass::Pending);
        assert_eq!(Status::CANCEL.class(), StatusClass::Cancel);
        assert_eq!(Status(0xC123).class(), StatusClass::Failure);
        assert_eq!(Status(0x0122).class(), StatusClass::Failure);
    }
}
