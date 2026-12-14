use crate::errors::SparusError;
use serde::Deserialize;
#[cfg(target_family = "unix")]
use std::os::unix::fs::PermissionsExt;
use std::{
  env,
  fs::{self, File},
  io::{self, copy},
  path::Path,
};
use tauri::{command, AppHandle, Runtime};
use tauri_plugin_store::{JsonValue, Store, StoreExt};

#[derive(Debug, Deserialize)]
pub struct Root {
  pub state: State,
}

#[derive(Debug, Deserialize)]
pub struct State {
  pub stable: Stable,
}

#[derive(Debug, Deserialize)]
pub struct Stable {
  pub version: String,
}

#[command]
pub fn get_current_path() -> Result<String, SparusError> {
  let path = env::current_dir()?;
  Ok(path.to_string_lossy().to_string())
}

#[command]
pub fn get_game_exe_name(path: String) -> Result<String, SparusError> {
  let path = Path::new(&path);
  let folder =
    fs::read_dir(path).map_err(|_| SparusError::Game("No Game installed".to_string()))?;
  for entry in folder {
    let entry = entry?;
    let meta = entry.metadata()?;
    let path = entry.path();

    if meta.is_file() && is_executable(&path) {
      return Ok(path.file_name().unwrap().to_string_lossy().to_string());
    }
  }
  Err(SparusError::Game("No Game installed".to_string()))
}

fn is_executable(path: &Path) -> bool {
  #[cfg(not(target_os = "windows"))]
  if let Ok(metadata) = path.metadata() {
    let permissions = metadata.permissions();
    permissions.mode() & 0o111 != 0
  } else {
    false
  }
  #[cfg(target_os = "windows")]
  if let Some(extension) = path.extension() {
    extension == "exe"
  } else {
    false
  }
}

pub fn version<R: Runtime>(app: AppHandle<R>) -> Result<String, SparusError> {
  let current_dir = get_current_path()?;
  let current_path = Path::new(&current_dir);
  let state_file = current_path.join(".update").join("state.json");
  if state_file.is_file() {
    let content = File::open(&state_file)?;
    let root: Root = serde_json::from_reader(content)?;
    Ok(root.state.stable.version)
  } else {
    initial_version(app)
  }
}

fn initial_version<R: Runtime>(app: AppHandle<R>) -> Result<String, SparusError> {
  let store = app.store("Sparus.json")?;
  match store.get("initial_version") {
    Some(version_json) => {
      if let tauri_plugin_store::JsonValue::String(version_string) = version_json {
        Ok(version_string)
      } else {
        Err(SparusError::NoVersion)
      }
    }
    None => Err(SparusError::NoVersion),
  }
}

pub fn get_or_set<R: Runtime>(store: &Store<R>, key: &str, default: &str) -> String {
  if let Some(JsonValue::String(value)) = store.get(key) {
    return value;
  }
  store.set(key, default);
  default.to_owned()
}

pub fn extract_plugin_archives(
  archive_dir: &Path,
  plugins_dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
  for entry in fs::read_dir(archive_dir)? {
    let entry = entry?;
    let archive_path = entry.path();
    if !archive_path.is_file()
      || archive_path.extension().and_then(|ext| ext.to_str()) != Some("zip")
    {
      continue;
    }

    let Some(plugin_name) = archive_path.file_stem().and_then(|name| name.to_str()) else {
      continue;
    };
    if plugin_name.is_empty()
      || !plugin_name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
      continue;
    }

    let plugin_dir = plugins_dir.join(plugin_name);
    if plugin_dir.exists() {
      continue;
    }

    let staging_dir = plugins_dir.join(format!(".{plugin_name}.extracting"));
    if staging_dir.exists() {
      fs::remove_dir_all(&staging_dir)?;
    }
    fs::create_dir_all(&staging_dir)?;

    let extraction_result = (|| -> Result<(), Box<dyn std::error::Error>> {
      let mut archive = zip::ZipArchive::new(fs::File::open(&archive_path)?)?;
      for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let Some(relative_path) = file.enclosed_name() else {
          return Err(
            io::Error::new(io::ErrorKind::InvalidData, "Unsafe path in plugin archive").into(),
          );
        };
        let destination = staging_dir.join(relative_path);
        if file.is_dir() {
          fs::create_dir_all(&destination)?;
        } else {
          if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
          }
          copy(&mut file, &mut fs::File::create(destination)?)?;
        }
      }
      Ok(())
    })();

    if let Err(error) = extraction_result {
      let _ = fs::remove_dir_all(&staging_dir);
      return Err(error);
    }

    fs::rename(staging_dir, plugin_dir)?;
  }

  Ok(())
}
