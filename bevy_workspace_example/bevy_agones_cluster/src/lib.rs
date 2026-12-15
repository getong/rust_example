#[cfg(feature = "k8s")]
pub mod cluster;
pub mod config;
pub mod protocol;
pub mod room;
pub mod server;

pub const SESSION_TOKEN_ANNOTATION: &str = "bevy.example.com/session-token";
