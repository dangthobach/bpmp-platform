//! Generated durable contracts and integrity-checked WIR artifact codec.

pub use bpmp_authz_contracts::authorization;

pub const PUBLIC_FILE_DESCRIPTOR_SET: &[u8] =
    tonic::include_file_descriptor_set!("bpmp_public_descriptor");

pub mod compiler {
    #[allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::missing_errors_doc,
        clippy::too_many_lines
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.compiler.v1.rs"));
    }
}

pub mod configuration {
    #[allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::missing_errors_doc
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.configuration.v1.rs"));
    }
}

pub mod engine {
    #[allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::large_enum_variant,
        clippy::missing_errors_doc,
        clippy::too_many_lines
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.engine.v1.rs"));
    }
}

pub mod governance {
    #[allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::missing_errors_doc,
        clippy::too_many_lines
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.governance.v1.rs"));
    }
}

pub mod raft {
    #[allow(
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::missing_errors_doc,
        clippy::too_many_lines
    )]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.raft.v1.rs"));
    }
}

pub mod storage {
    #[allow(clippy::doc_markdown)]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.storage.v1.rs"));
    }
}

pub mod wir {
    #[allow(clippy::doc_markdown)]
    pub mod v1 {
        include!(concat!(env!("OUT_DIR"), "/bpmp.wir.v1.rs"));
    }
}

mod wir_artifact;

pub use bpmp_authz_contracts::{
    AUTHORIZATION_BUNDLE_SCHEMA_VERSION, AUTHORIZATION_PROOF_SCHEMA_VERSION, ActorProofCodec,
    AuthorizationArtifactError, AuthorizationArtifactLimits, AuthorizationArtifactSigner,
    AuthorizationBundleCodec, AuthorizationKeyring, AuthorizationProofError,
    AuthorizationProofLimits, AuthorizationRevokeCodec, WorkloadProofCodec,
};

pub use wir_artifact::{
    ArtifactError, Ed25519Signer, Ed25519Verifier, WIR_SCHEMA_VERSION, WirArtifactSigner,
    WirArtifactVerifier, WirCodec,
};
