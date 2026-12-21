//! The session operations of the WithNav harness over HTTP, shared by every host that serves
//! them: `nav` (`/v1/sessions/...`) and the assistant (`/api/v1/conversations/...`).
//!
//! Each operation is a plain function over a harness [`Service`](withnav_harness::session::Service):
//! it parses and validates a request, builds the harness command, and maps the result to the
//! response body, returning `Result<Body, ServerError>`. Nothing here is mounted: the host owns
//! its routes, its URLs, its authentication, the guard it applies before an operation, which
//! sessions a caller may reach, and how a [`ServerError`](withnav_harness::error::ServerError)
//! becomes a response.
//!
//! - [`request`]: request bodies, the server-assigned sender, a posted message's command.
//! - [`create`]: validating and running a session start or resume.
//! - [`listing`]: a workspace's conversations as the list body.
//! - [`catalog`]: the model catalogue body.
//! - [`permission`]: the Captain's answer to a permission request.
//! - [`sse`]: a subscription as an SSE response (`id:` = event `seq`, `Last-Event-ID` resume,
//!   one `resync` control frame for a rejected cursor).

pub mod catalog;
pub mod create;
pub mod listing;
pub mod permission;
pub mod request;
pub mod sse;
