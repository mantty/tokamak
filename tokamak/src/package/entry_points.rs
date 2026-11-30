//! The runtime's optional parts, which an app links only when it uses them:
//! the symbol each part exports its entry point as.

/// The symbol the runtime's storage part exports its entry point as. An app
/// links the part only when the binary holding the runtime exports this
/// symbol.
pub const STORAGE_ENTRY_POINT: &str = "tokamak_storage";

/// The symbol the runtime's development part exports its entry point as. An
/// app links the part, which starting a development runtime needs, only when
/// the binary holding the runtime exports this symbol.
pub const DEVELOPMENT_ENTRY_POINT: &str = "tokamak_development";
