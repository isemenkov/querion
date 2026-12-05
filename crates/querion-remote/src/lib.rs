//! `ssh://` targets and the host names of an OpenSSH client config,
//! without I/O: what the database connections' ssh tunnels use.

pub mod ssh_config;
mod target;

pub use target::{Target, TargetError, TargetPath};
