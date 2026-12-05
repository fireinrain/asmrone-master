use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("could not open an audio output device: {0}")]
    AudioDevice(String),

    #[error("could not decode audio file `{path}`: {source}")]
    Decode {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("terminal error: {0}")]
    Terminal(String),

    #[error("audio error: {0}")]
    Audio(String),

    #[error("io error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, PlayerError>;
