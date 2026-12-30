//! The tests of the agent modules: the shared workspace fixture, and the
//! agent loop's end-to-end tests (permission path, images). The loop's own
//! inline tests stay in `run_loop`.

pub(crate) mod workspace;

#[cfg(test)]
pub(crate) mod image;
#[cfg(test)]
pub(crate) mod permission;
