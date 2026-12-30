pub mod gateway;
pub mod rest;

pub use rest::{FilePart, Rest};

/// Drapeau de message « visible seulement par l'auteur du clic ».
pub const EPHEMERAL: u64 = 64;

/// Types de canaux utilisés par les outils.
pub mod channel_type {
    pub const TEXT: u64 = 0;
    pub const VOICE: u64 = 2;
    pub const CATEGORY: u64 = 4;
    pub const STAGE: u64 = 13;
    pub const FORUM: u64 = 15;
    pub const MEDIA: u64 = 16;
}
