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
mod local_plugins;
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
      let app_config_dir = app
        .path()
        .app_config_dir()
        .expect("Unable to access to config directory");
      let app_data_dir = app
        .path()
        .app_data_dir()
        .expect("Unable to access to data directory");
      let store_file_destination = app_config_dir.join(config_file);
      *frontend_asset_dir_for_setup
        .write()
        .expect("frontend asset path lock poisoned") = Some(app_config_dir.join("frontend"));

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
        fs::create_dir_all(&app_config_dir).expect("Cannot create app config directory");
        fs::write(&store_file_destination, &store_file_content)
          .expect("Cannot copy default Store file");
      }

      local_plugins::load(app, &app_data_dir)?;

      let store = app.store("Sparus.json")?;
      let cms_url = utils::get_or_set(&store, "cms_url", "http://127.0.0.1:8112");
      let repository_url = utils::get_or_set(&store, "repository_url", "http://127.0.0.1:8012");
      let repository_name = utils::get_or_set(&store, "repository_name", "kataster");
      let plugins_public_key = utils::get_or_set(&store, "plugins_public_key", "");
      store.save()?;

      tauri::async_runtime::spawn(rpc::start_rpc_client(
        app.handle().clone(),
        app_data_dir.clone(),
        cms_url,
        repository_url,
        repository_name,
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
