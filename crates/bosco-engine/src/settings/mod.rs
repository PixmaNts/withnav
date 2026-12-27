//! The settings a run reads, as typed values. The store keeps the rest.

/// How long the detail of a finished run is kept, and whether it is erased after that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Retention {
    pub enabled: bool,
    pub days: u64,
}

impl Retention {
    /// The durations the owner may choose, in days: one day to ten years.
    pub const DAYS: std::ops::RangeInclusive<u64> = 1..=3650;

    pub fn is_valid(self) -> bool {
        Self::DAYS.contains(&self.days)
    }
}

/// On at 30 days unless the owner chose otherwise (owner's decision of 2026-12-21), so a home
/// upgraded from a version without the purge follows it too.
impl Default for Retention {
    fn default() -> Self {
        Self {
            enabled: true,
            days: 30,
        }
    }
}
