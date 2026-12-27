//! Time rules of the assistant, pure: time zones and daylight-saving changes, question
//! deadlines and schedule catch-up. No clock is read here; callers pass the instants.

pub mod cron;
pub mod instant;
pub mod schedule;
pub mod zone;
