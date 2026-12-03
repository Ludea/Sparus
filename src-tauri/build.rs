use protox::prost::Message;
use std::{
  env, fs,
  path::{Path, PathBuf},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let proto_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../proto");
  let sparus_proto = proto_dir.join("sparus.proto");

  if !Path::new("Sparus.json").exists() {
    fs::copy("Sparus-sample.json", "Sparus.json")?;
  }

  let file_descriptors = protox::compile([&sparus_proto], [&proto_dir])?;

  let file_descriptor_path = PathBuf::from(env::var("OUT_DIR")?).join("file_descriptor_set.bin");
  fs::write(&file_descriptor_path, file_descriptors.encode_to_vec())?;

  tauri_build::try_build(
    tauri_build::Attributes::new().codegen(tauri_build::CodegenContext::new()),
  )?;

  tonic_prost_build::configure()
    .skip_protoc_run()
    .file_descriptor_set_path(&file_descriptor_path)
    .compile_protos(&[sparus_proto], &[proto_dir])?;

  Ok(())
}
