//! Compiles the wire protocol schema in `proto/` into Rust types.
//! Uses protox (a pure-Rust protobuf compiler), so building needs no system `protoc`.

const SCHEMA_ROOT: &str = "../../proto";
const SCHEMA: &str = "../../proto/factory/v1/factory.proto";
/// factoryd ↔ claktory-apps, internal.
const APPS: &str = "../../proto/factory/apps/v1/host.proto";

#[derive(Debug, thiserror::Error)]
enum BuildError {
    #[error("invalid protocol schema: {0}")]
    Schema(#[from] protox::Error),
    #[error("could not generate Rust types: {0}")]
    Codegen(#[from] std::io::Error),
}

fn main() -> Result<(), BuildError> {
    println!("cargo:rerun-if-changed={SCHEMA_ROOT}");
    let descriptors = protox::compile([SCHEMA, APPS], [SCHEMA_ROOT])?;
    // Maps as BTreeMap: the same state always encodes to the same bytes, so
    // a connection can tell what changed (WorkspacePatch).
    prost_build::Config::new()
        .btree_map(["."])
        .boxed(".factory.v1.ServerMessage.body.workspace")
        .boxed(".factory.v1.ServerMessage.body.workspace_patch")
        // An entry is the largest of the rest by far: inline, it would make
        // every server message on a connection's stack as large.
        .boxed(".factory.v1.ServerMessage.body.entry")
        .boxed(".factory.v1.ServerMessage.body.chat_entry")
        .compile_fds(descriptors)?;
    Ok(())
}
