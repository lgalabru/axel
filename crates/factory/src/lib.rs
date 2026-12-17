//! Load, resolve and validate a factory tree (Open Factory Spec 0.2.0; RFD 0011).
//!
//! [`load`] reads a tree under a root, parses every file the spec defines,
//! resolves the inheritance rules of spec §4, checks the cross-file rules of
//! §5, and reports what Axel can honor. It is pure apart from the bounded read:
//! no network, no model, no process, no store.
//!
//! The result is an [`EffectiveFactory`] when the tree has no `Error`, and the
//! [`Diagnostic`]s in every case. `Unsupported` diagnostics never stop the
//! load; they say which parts Axel would refuse to apply or run.

mod blueprint;
mod diagnostic;
mod digest;
pub mod limits;
mod load;
mod model;
mod parse;
mod raw;
mod read;
mod resolve;
mod shape;
mod support;
mod validate;
mod xaxel;

pub use blueprint::{Blueprint, Edge, EdgeTarget, Gate, NextChooser, Scope, ScopeId, Stage, StageBody, StageId};
pub use diagnostic::{Category, Diagnostic, DiagnosticCode, Severity};
pub use digest::Digest;
pub use load::{Loaded, load};
pub use model::{
    Automation, EffectiveFactory, Harness, Repository, SourceVersion, Trigger, Worker, WorkerId,
    WorkerRole,
};
pub use support::{SUPPORT, Support, SupportEntry};
pub use xaxel::{Autonomy, FactoryLimits, Mode};

/// The only spec revision this crate reads natively.
pub const SCHEMA_VERSION: &str = "0.2.0";

/// The label Warp's published examples use, read as an alias of 0.2.0 through
/// a closed list of renames (RFD 0011, D5).
pub const SCHEMA_VERSION_WARP_ALPHA: &str = "v1alpha1";

/// The directories inside a factory that hold local state, not the spec tree
/// (RFD 0011, "On disk"). The reader never enters them.
pub const LOCAL_DIRECTORIES: [&str; 3] = ["repos", "worktrees", "local"];

#[cfg(test)]
mod tests;
