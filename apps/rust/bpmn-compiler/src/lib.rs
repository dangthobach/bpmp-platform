//! Ahead-of-time BPMN compiler.

mod bpmn_profile;
mod codegen;
mod compiler;
mod diagnostic;
pub mod dialect;
pub mod dmn_extended;
pub mod flowable_c7_adapter;
pub mod juel_to_feel;
mod printer;
mod progressive_view;

pub mod moddle {
    include!(concat!(env!("OUT_DIR"), "/bpmp_moddle_types.rs"));
}

pub use codegen::CodegenError;
pub use compiler::{
    BpmnCompiler, CompilationProfile, CompilerConfigError, CompilerLimits, SourceDocument,
};
pub use diagnostic::{CompileDiagnostic, DiagnosticKind, SourceSpan};
pub use dialect::{
    BpmnDialect, ConversionReport, DialectConflictError, DialectDetection, detect_dialect,
};
pub use juel_to_feel::{JuelTranslationError, is_juel_expression, translate_juel_to_feel};
pub use printer::PrintError;
pub use progressive_view::{ProgressiveModel, ProgressiveViewError, ViewMode};
