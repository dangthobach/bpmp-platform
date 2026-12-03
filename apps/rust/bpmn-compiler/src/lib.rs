//! Ahead-of-time BPMN compiler.

mod bpmn_profile;
mod codegen;
mod compiler;
mod diagnostic;
mod printer;
mod progressive_view;

pub use codegen::CodegenError;
pub use compiler::{
    BpmnCompiler, CompilationProfile, CompilerConfigError, CompilerLimits, SourceDocument,
};
pub use diagnostic::{CompileDiagnostic, DiagnosticKind, SourceSpan};
pub use printer::PrintError;
pub use progressive_view::{ProgressiveModel, ProgressiveViewError, ViewMode};
