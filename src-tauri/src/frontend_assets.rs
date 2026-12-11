use std::{
  borrow::Cow,
  path::{Component, Path, PathBuf},
  sync::{Arc, RwLock},
};
use tauri::{
  utils::assets::{AssetKey, AssetsIter, CspHash},
  Runtime,
};

pub struct FrontendAssets<R: Runtime> {
  embedded: Box<dyn tauri::Assets<R>>,
  frontend_dir: Arc<RwLock<Option<PathBuf>>>,
}

pub struct EmptyAssets;

impl<R: Runtime> tauri::Assets<R> for EmptyAssets {
  fn get(&self, _key: &AssetKey) -> Option<Cow<'_, [u8]>> {
    None
  }

  fn iter(&self) -> Box<AssetsIter<'_>> {
    Box::new(std::iter::empty())
  }

  fn csp_hashes(&self, _html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
    Box::new(std::iter::empty())
  }
}

impl<R: Runtime> FrontendAssets<R> {
  pub fn new(
    embedded: Box<dyn tauri::Assets<R>>,
    frontend_dir: Arc<RwLock<Option<PathBuf>>>,
  ) -> Self {
    Self {
      embedded,
      frontend_dir,
    }
  }
}

fn safe_relative_path(key: &str) -> Option<&str> {
  let relative = key.trim_start_matches('/');
  if relative.is_empty()
    || Path::new(relative)
      .components()
      .any(|component| !matches!(component, Component::Normal(_)))
  {
    return None;
  }
  Some(relative)
}

impl<R: Runtime> tauri::Assets<R> for FrontendAssets<R> {
  fn setup(&self, app: &tauri::App<R>) {
    self.embedded.setup(app);
  }

  fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
    if let Some(relative) = safe_relative_path(key.as_ref()) {
      let frontend_dir = self.frontend_dir.read().ok().and_then(|path| path.clone());
      if let Some(frontend_dir) = frontend_dir {
        let path = frontend_dir.join(relative);
        if path.is_file() {
          if let Ok(contents) = std::fs::read(path) {
            return Some(Cow::Owned(contents));
          }
        }
        let html_path = frontend_dir.join(format!("{relative}.html"));
        if html_path.is_file() {
          if let Ok(contents) = std::fs::read(html_path) {
            return Some(Cow::Owned(contents));
          }
        }
        let index_path = frontend_dir.join(relative).join("index.html");
        if index_path.is_file() {
          if let Ok(contents) = std::fs::read(index_path) {
            return Some(Cow::Owned(contents));
          }
        }
      }
    }
    self.embedded.get(key)
  }

  fn iter(&self) -> Box<AssetsIter<'_>> {
    self.embedded.iter()
  }

  fn csp_hashes(&self, html_path: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
    self.embedded.csp_hashes(html_path)
  }
}
