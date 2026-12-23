use std::{
  error::Error,
  fs, io,
  path::{Path, PathBuf},
};

use semver::Version;
use tauri::{App, Manager, Runtime};
use tauri_plugin_module_federation::LocalRemotes;

use crate::utils;

pub fn is_valid_name(name: &str) -> bool {
  !name.is_empty()
    && !name.starts_with('.')
    && name
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn version(plugin_dir: &Path) -> Option<Version> {
  let wasm = fs::read_dir(plugin_dir)
    .ok()?
    .filter_map(Result::ok)
    .map(|entry| entry.path())
    .find(|path| path.extension().is_some_and(|ext| ext == "wasm"))?;
  let (_, version) = wasm.file_stem()?.to_str()?.rsplit_once("_v")?;

  Version::parse(version).ok()
}

pub fn installed(plugins_dir: &Path) -> io::Result<Vec<(String, PathBuf)>> {
  let mut plugins = Vec::new();
  for entry in fs::read_dir(plugins_dir)? {
    let entry = entry?;
    let path = entry.path();
    let name = entry.file_name().to_string_lossy().into_owned();
    if path.is_dir() && is_valid_name(&name) {
      plugins.push((name, path));
    }
  }
  Ok(plugins)
}

pub fn register_remote<R: Runtime>(
  manager: &impl Manager<R>,
  name: &str,
  plugin_dir: PathBuf,
) -> Result<(), String> {
  if !plugin_dir.join("frontend.js").is_file() {
    return Ok(());
  }
  let prefix = format!("https://plugins.sparus.app/{name}/");

  manager
    .state::<LocalRemotes>()
    .set(&prefix, plugin_dir)
    .map_err(|error| format!("Failed to register local remote {name}: {error}"))
}

fn copy_bundled_dir(source: &Path, destination: &Path) -> io::Result<()> {
  fs::create_dir_all(destination)?;
  for entry in fs::read_dir(source)? {
    let entry = entry?;
    let target = destination.join(entry.file_name());
    let kind = entry.file_type()?;
    if kind.is_dir() {
      copy_bundled_dir(&entry.path(), &target)?;
    } else if kind.is_file() {
      fs::copy(entry.path(), target)?;
    }
  }
  Ok(())
}

fn install_bundled<R: Runtime>(app: &App<R>, app_data_dir: &Path) -> Result<bool, Box<dyn Error>> {
  let bundled_dir = app
    .path()
    .resolve("plugins", tauri::path::BaseDirectory::Resource)?;
  if !bundled_dir.exists() {
    return Ok(false);
  }

  let work_dir = app_data_dir.join(".bundled-plugins");
  let archives_dir = work_dir.join("archives");
  let extracted_dir = work_dir.join("extracted");
  if work_dir.exists() {
    fs::remove_dir_all(&work_dir)?;
  }
  fs::create_dir_all(&archives_dir)?;
  fs::create_dir_all(&extracted_dir)?;

  for entry in fs::read_dir(&bundled_dir)? {
    let entry = entry?;
    if entry.path().is_file() {
      fs::copy(entry.path(), archives_dir.join(entry.file_name()))?;
    } else if entry.file_type()?.is_dir() {
      let name = entry.file_name().to_string_lossy().into_owned();
      if is_valid_name(&name) {
        copy_bundled_dir(&entry.path(), &extracted_dir.join(name))?;
      }
    }
  }
  utils::extract_plugin_archives(&archives_dir, &extracted_dir)?;

  let plugins_dir = app_data_dir.join("plugins");
  for (name, source) in installed(&extracted_dir)? {
    let plugin_name = name
      .rsplit_once("_v")
      .filter(|(_, version)| Version::parse(version).is_ok())
      .map_or(name.as_str(), |(plugin, _)| plugin);
    if !is_valid_name(plugin_name) {
      continue;
    }
    let destination = plugins_dir.join(plugin_name);
    if !destination.exists() {
      fs::rename(source, destination)?;
    }
  }
  fs::remove_dir_all(&work_dir)?;

  Ok(true)
}

pub fn load<R: Runtime>(app: &App<R>, app_data_dir: &Path) -> Result<(), Box<dyn Error>> {
  let plugins_dir = app_data_dir.join("plugins");
  fs::create_dir_all(&plugins_dir)?;

  // Run only once, so that plugins deleted by the server do not come back.
  let marker = app_data_dir.join(".bundled-installed");
  if !marker.exists() && install_bundled(app, app_data_dir)? {
    fs::write(marker, "")?;
  }

  for (name, plugin_dir) in installed(&plugins_dir)? {
    if let Err(error) = register_remote(app, &name, plugin_dir) {
      eprintln!("{error}");
    }
  }

  Ok(())
}

#[cfg(test)]
mod tests {
  use super::is_valid_name;

  #[test]
  fn rejects_unsafe_names() {
    for name in ["", ".", "..", ".plugin.previous", "a/b", "a\\b"] {
      assert!(!is_valid_name(name), "{name:?} should be rejected");
    }
    assert!(is_valid_name("plugin"));
  }
}
