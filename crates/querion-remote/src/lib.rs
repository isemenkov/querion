//! Remote projects without I/O: `ssh://` targets, the SFTP v3 packets,
//! framing and status codes the binary speaks to the server over the
//! ssh child's pipes, and the host names of an OpenSSH client config.

mod framer;
mod sftp;
pub mod ssh_config;
mod target;

pub use framer::{FrameError, Framer, MAX_PACKET};
pub use sftp::{
    Attrs, DecodeError, Entry, Extensions, Limits, OpenFlags, Reply, Request, Status, StatusCode,
    VERSION, decode_init, decode_reply, decode_request, decode_version, encode_init, encode_reply,
    encode_request, encode_version, parse_limits,
};
pub use target::{Target, TargetError, TargetPath, is_target};
