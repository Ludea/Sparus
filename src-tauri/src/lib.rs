use std::fs;
use tauri::{Builder, Manager, Runtime, WebviewWindowBuilder};
use tauri_plugin_store::StoreExt;

#[cfg(desktop)]
use tauri::RunEvent;
#[cfg(desktop)]
use tauri_plugin_autostart::MacosLauncher;
#[cfg(mobile)]
use tauri_plugin_fs::FsExt;

mod errors;
mod frontend_assets;
mod plugins;
mod rpc;
#[cfg(desktop)]
mod tray;
mod updater;
mod utils;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  run_app(tauri::Builder::default());
}

pub fn run_app<R: Runtime>(mut builder: Builder<R>) {
  let spawner: updater::LocalSpawner<R> = updater::LocalSpawner::new();
  let plugins_manager: plugins::PluginSystem = plugins::PluginSystem::new();

  let mut context = tauri::tauri_build_context!();
  let frontend_asset_dir = std::sync::Arc::new(std::sync::RwLock::new(None));
  let embedded_assets = context.set_assets(Box::new(frontend_assets::EmptyAssets));
  context.set_assets(Box::new(frontend_assets::FrontendAssets::new(
    embedded_assets,
    frontend_asset_dir.clone(),
  )));
  let frontend_asset_dir_for_setup = frontend_asset_dir;

  builder = builder
    .manage(spawner)
    .manage(plugins_manager.clone())
    .setup(move |app| {
      let config_file = "Sparus.json";
      let store_file_content;
      let app_data_dir = app
        .path()
        .app_data_dir()
        .expect("Unable to access to config directory");
      let store_file_destination = app_data_dir.join(config_file);
      *frontend_asset_dir_for_setup
        .write()
        .expect("frontend asset path lock poisoned") = Some(app_data_dir.join("frontend"));

      #[cfg(mobile)]
      {
        let resource_file = app
          .path()
          .resolve(config_file, tauri::path::BaseDirectory::Resource)?;
        store_file_content = app.fs().read_to_string(&resource_file)?;
      }

      #[cfg(desktop)]
      let mut window;
      #[cfg(mobile)]
      let window;

      window = WebviewWindowBuilder::new(app, "main", Default::default());

      #[cfg(desktop)]
      {
        let resource_file = app
          .path()
          .resource_dir()
          .expect("Unable to get resource directory")
          .join(config_file);
        store_file_content = fs::read_to_string(&resource_file)?;
        window = window.inner_size(800., 600.).decorations(false);

        let handle = app.handle();
        tray::create_tray(handle)?;
      }

      window.build()?;

      if !store_file_destination.exists() {
        fs::create_dir_all(&app_data_dir).expect("Cannot create app data directory");
        fs::write(&store_file_destination, &store_file_content)
          .expect("Cannot copy default Store file");
      }

      let plugins_dir = app_data_dir.join("plugins");
      let plugin_remotes_file = app_data_dir.join(".plugin-remotes");
      fs::create_dir_all(&app_data_dir)?;
      let plugin_names = if plugin_remotes_file.exists() {
        fs::read_to_string(&plugin_remotes_file)?
          .lines()
          .map(str::to_owned)
          .collect::<Vec<_>>()
      } else {
        let bundled_plugins_dir = app
          .path()
          .resolve("plugins", tauri::path::BaseDirectory::Resource)?;
        let bundled_archives_dir = app_data_dir.join(".bundled-plugins");
        fs::create_dir_all(&plugins_dir)?;

        if bundled_archives_dir.exists() {
          fs::remove_dir_all(&bundled_archives_dir)?;
        }
        fs::create_dir_all(&bundled_archives_dir)?;
        if bundled_plugins_dir.exists() {
          for entry in fs::read_dir(&bundled_plugins_dir)? {
            let entry = entry?;
            let source = entry.path();
            if source.is_file() {
              let destination = bundled_archives_dir.join(entry.file_name());
              fs::copy(source, destination)?;
            }
          }
        }
        utils::extract_plugin_archives(&bundled_archives_dir, &plugins_dir)?;
        fs::remove_dir_all(&bundled_archives_dir)?;

        let mut plugin_names = Vec::new();
        for entry in fs::read_dir(&plugins_dir)? {
          let entry = entry?;
          let path = entry.path();
          if !path.is_dir() || !path.join("frontend.js").is_file() {
            continue;
          }

          plugin_names.push(entry.file_name().to_string_lossy().into_owned());
        }
        fs::write(&plugin_remotes_file, plugin_names.join("\n"))?;
        plugin_names
      };

      let local_remotes = app.state::<tauri_plugin_module_federation::LocalRemotes>();
      for name in plugin_names {
        let prefix = format!("https://plugins.sparus.app/{name}/");
        if let Err(error) = local_remotes.set(&prefix, plugins_dir.join(&name)) {
          eprintln!("Failed to register local remote {name}: {error}");
        }
      }
      let store = app.store("Sparus.json")?;
      let cms_url = match store.get("cms_url") {
        Some(url_json) => {
          if let tauri_plugin_store::JsonValue::String(url_string) = url_json {
            url_string
          } else {
            "http://127.0.0.1:8112".to_string()
          }
        }
        None => "http://127.0.0.1:8112".to_string(),
      };

      let repository_url = match store.get("repository_url") {
        Some(url_json) => {
          if let tauri_plugin_store::JsonValue::String(url_string) = url_json {
            url_string
          } else {
            "http://127.0.0.1:8012".to_string()
          }
        }
        None => "http://127.0.0.1:8012".to_string(),
      };

      let launcher_name = match store.get("launcher_name") {
        Some(name_json) => {
          if let tauri_plugin_store::JsonValue::String(launcher_name_string) = name_json {
            launcher_name_string
          } else {
            "kataster".to_string()
          }
        }
        None => "kataster".to_string(),
      };

      let plugins_public_key = match store.get("plugins_public_key") {
        Some(key_json) => {
          if let tauri_plugin_store::JsonValue::String(key) = key_json {
            key
          } else {
            String::new()
          }
        }
        None => String::new(),
      };

      tauri::async_runtime::spawn(rpc::start_rpc_client(
        app.handle().clone(),
        app_data_dir.clone(),
        cms_url,
        repository_url,
        launcher_name,
        plugins_public_key,
      ));

      Ok(())
    })
    .plugin(tauri_plugin_module_federation::init(None))
    .plugin(tauri_plugin_os::init())
    .plugin(tauri_plugin_notification::init())
    .plugin(tauri_plugin_http::init())
    .plugin(tauri_plugin_store::Builder::default().build());

  #[cfg(mobile)]
  {
    builder = builder.plugin(tauri_plugin_fs::init());
  }

  #[cfg(desktop)]
  {
    builder = builder
      .plugin(tauri_plugin_dialog::init())
      .plugin(tauri_plugin_shell::init())
      .plugin(tauri_plugin_process::init())
      .plugin(tauri_plugin_single_instance::init(|_, _, _| {}))
      .plugin(tauri_plugin_autostart::init(
        MacosLauncher::LaunchAgent,
        None,
      ));
  }

  let app = builder
    .invoke_handler(tauri::generate_handler![
      updater::update_workspace,
      updater::update_available,
      plugins::call_wasm_plugin_function,
      plugins::js_plugins_path,
      plugins::drop_wasm_plugin_resource,
      plugins::unload_wasm_plugin,
      utils::get_current_path,
      utils::get_game_exe_name
    ])
    .build(context)
    .expect("error while building Sparus application");

  app.run(move |_app_handle, _event| {
    #[cfg(desktop)]
    if let RunEvent::ExitRequested { api, code, .. } = &_event {
      if code.is_none() {
        api.prevent_exit();
      }
    }
  });
}
