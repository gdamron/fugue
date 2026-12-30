//! Why an edit, a write or a control operation on a running invention did
//! not take effect.

/// Why an operation on a running invention was refused.
#[derive(Debug)]
#[non_exhaustive]
pub enum GraphCommandError {
    /// The audio thread has stopped, so commands can no longer be delivered.
    AudioThreadStopped,
    /// The requested module type is not registered.
    UnknownModuleType(String),
    /// The module factory failed to build the module.
    ModuleBuildFailed(String),
    /// The referenced module does not exist in the graph.
    UnknownModule(String),
    /// The referenced port does not exist on the module.
    InvalidPort(String),
    /// The two ports are already connected; the message names them.
    AlreadyConnected(String),
    /// A module control operation failed (invalid key, etc.).
    ControlError(String),
    /// The write plays a note by hand (a key pressed, a drum hit) and the
    /// piece is paused, so it was dropped; holds the control, as
    /// `module.key`.
    Paused(String),
    /// The audio thread has not drained the queued input writes, so the
    /// write was not queued.
    QueueFull,
    /// Another change was published after this one was prepared, so it was
    /// refused with nothing changed. Prepare it again against the current
    /// topology.
    TopologyMoved,
}

impl std::fmt::Display for GraphCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphCommandError::AudioThreadStopped => {
                write!(f, "audio thread has stopped; command not delivered")
            }
            GraphCommandError::UnknownModuleType(t) => {
                write!(f, "unknown module type: {}", t)
            }
            GraphCommandError::ModuleBuildFailed(msg) => {
                write!(f, "module build failed: {}", msg)
            }
            GraphCommandError::UnknownModule(id) => {
                write!(f, "unknown module: {}", id)
            }
            GraphCommandError::InvalidPort(msg) => {
                write!(f, "invalid port: {}", msg)
            }
            GraphCommandError::AlreadyConnected(msg) => f.write_str(msg),
            GraphCommandError::ControlError(msg) => {
                write!(f, "control error: {}", msg)
            }
            GraphCommandError::Paused(control) => {
                write!(f, "the piece is paused, so '{control}' was dropped")
            }
            GraphCommandError::QueueFull => {
                write!(
                    f,
                    "the audio thread's queue is full; nothing was delivered, retry"
                )
            }
            GraphCommandError::TopologyMoved => {
                write!(
                    f,
                    "the graph changed while this change was prepared; nothing was applied"
                )
            }
        }
    }
}

impl std::error::Error for GraphCommandError {}
