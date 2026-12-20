use anyhow::{Context, bail};
use clap::Subcommand;
use color_print::cprintln;
use itertools::Itertools;
use nitrolaunch::core::io::{json_from_file, json_to_file_pretty};
use nitrolaunch::plugin::PluginManager;
use nitrolaunch::plugin::install::get_verified_plugins;
use nitrolaunch::plugin_crate::plugin::PluginManifest;
use nitrolaunch::shared::lang::translate::TranslationKey;
use nitrolaunch::shared::output::{MessageContents, NitroOutput};
use nitrolaunch::shared::versions::parse_single_versioned_string;
use nitrolaunch::shared::{NitroIcon, translate};
use reqwest::Client;
use std::ops::DerefMut;
use std::path::PathBuf;

use super::CmdData;
use crate::commands::call_plugin_subcommand;
use crate::commands::config::{edit_plugins, edit_temp_file};
use crate::output::{HYPHEN_POINT, icon};

#[derive(Debug, Subcommand)]
pub enum PluginSubcommand {
	#[command(about = "List all enabled plugins")]
	#[clap(alias = "ls")]
	List {
		/// Whether to remove formatting and warnings from the output
		#[arg(short, long)]
		raw: bool,
		/// Whether to filter only the loaded plugins
		#[arg(short, long)]
		loaded: bool,
	},
	#[command(about = "Print useful information about a plugin")]
	Info { plugin: String },
	#[command(about = "Install one or more plugins from the verified list")]
	Install {
		/// The plugins to install
		plugins: Vec<String>,
		/// The version of the plugins to install. Defaults to the latest version.
		/// You can also specify each plugin name with @version at the end to override
		/// this global version per-plugin
		#[arg(short, long)]
		version: Option<String>,
		/// Plugin ZIP files to install
		#[arg(short, long)]
		files: Vec<String>,
		/// Whether to install the plugin even if it is already installed
		#[arg(short, long)]
		force: bool,
	},
	#[command(about = "Uninstall a plugin")]
	Uninstall { plugin: String },
	#[command(about = "Update one or more plugins from the verified list")]
	Update {
		/// The plugins to install. Can be empty to update all plugins
		plugins: Vec<String>,
	},
	#[command(about = "Browse installable plugins")]
	Browse,
	#[command(about = "Enable a plugin")]
	Enable { plugin: String },
	#[command(about = "Disable a plugin")]
	Disable { plugin: String },
	#[command(about = "Edit configuration for a plugin")]
	Edit {
		/// The plugin to edit. Omit it to edit the plugins file
		plugin: Option<String>,
	},
	#[clap(external_subcommand)]
	External(Vec<String>),
}

pub async fn run(command: PluginSubcommand, data: &mut CmdData<'_>) -> anyhow::Result<()> {
	match command {
		PluginSubcommand::List { raw, loaded } => list(data, raw, loaded).await,
		PluginSubcommand::Info { plugin } => info(data, plugin).await,
		PluginSubcommand::Install {
			plugins,
			version,
			files,
			force,
		} => install(data, plugins, version, files, force).await,
		PluginSubcommand::Uninstall { plugin } => uninstall(data, plugin).await,
		PluginSubcommand::Update { plugins } => update(data, plugins).await,
		PluginSubcommand::Browse => browse(data).await,
		PluginSubcommand::Enable { plugin } => enable(data, plugin).await,
		PluginSubcommand::Disable { plugin } => disable(data, plugin).await,
		PluginSubcommand::Edit { plugin } => edit(data, plugin).await,
		PluginSubcommand::External(args) => {
			call_plugin_subcommand(args, Some("plugin"), data).await
		}
	}
}

async fn list(data: &mut CmdData<'_>, raw: bool, loaded: bool) -> anyhow::Result<()> {
	data.ensure_config(!raw).await?;
	let config = data.config.get_mut();

	let mut available_plugins = PluginManager::get_available_plugins(&data.paths)
		.context("Failed to get list of available plugins")?;
	available_plugins.sort_by_key(|x| x.0.clone());

	let lock = config.plugins.get_lock().await;
	let loaded_plugins: Vec<_> = lock.manager.iter_plugins().map(|x| x.get_id()).collect();

	for (plugin_id, plugin_path) in available_plugins {
		let is_loaded = loaded_plugins.contains(&&plugin_id);
		if loaded && !is_loaded {
			continue;
		}

		if raw {
			println!("{}", plugin_id);
		} else if is_loaded {
			cprintln!(
				"{}[<s><g>{}]</> {}</> [<g>Enabled</>]",
				HYPHEN_POINT,
				icon(NitroIcon::Check),
				plugin_id
			);
		} else {
			let is_valid = json_from_file::<PluginManifest>(plugin_path).is_ok();
			if is_valid {
				cprintln!("{}[ ] {} [Disabled]", HYPHEN_POINT, plugin_id);
			} else {
				cprintln!("{}[ ] <r>{} [Invalid]", HYPHEN_POINT, plugin_id);
			}
		}
	}

	Ok(())
}

async fn info(data: &mut CmdData<'_>, plugin: String) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get_mut();

	let lock = config.plugins.get_lock().await;
	let plugin = lock
		.manager
		.iter_plugins()
		.find(|x| x.get_id() == &plugin)
		.context("Plugin does not exist")?;

	cprintln!(
		"<s>Plugin <b>{}</>:",
		plugin
			.get_manifest()
			.meta
			.name
			.as_ref()
			.unwrap_or(plugin.get_id())
	);
	if let Some(description) = &plugin.get_manifest().meta.description {
		cprintln!("{}", description);
	}
	cprintln!("{}<s>ID:</> {}", HYPHEN_POINT, plugin.get_id());
	if let Some(version) = &plugin.get_manifest().version {
		cprintln!("{}<s>Version:</> {}", HYPHEN_POINT, version);
	}

	Ok(())
}

pub(crate) async fn install(
	data: &mut CmdData<'_>,
	plugins: Vec<String>,
	version: Option<String>,
	files: Vec<String>,
	force: bool,
) -> anyhow::Result<()> {
	if plugins.is_empty() && files.is_empty() {
		bail!("No plugins were provided to install");
	}

	let client = Client::new();

	let verified_list = get_verified_plugins(&client, false)
		.await
		.context("Failed to get verified plugin list")?;

	if plugins.len() > 1 && version.is_some() {
		bail!("Cannot specify a version for multiple plugins");
	}

	for plugin in plugins {
		let (plugin_id, version_override) = parse_single_versioned_string(&plugin);
		let version = version_override.or(version.as_deref());

		if !force
			&& PluginManager::plugin_exists_with_optional_version(&plugin_id, version, &data.paths)
		{
			data.output.display(MessageContents::Success(translate!(
				data.output,
				SkippingInstalledPlugin,
				"plugin" = plugin_id
			)));
			continue;
		}

		let Some(plugin) = verified_list.get(plugin_id) else {
			bail!("Unknown plugin '{plugin_id}'");
		};

		let mut process = data.output.get_process();

		let message = translate!(process, StartInstallingPlugin, "plugin" = plugin_id);
		process.display(MessageContents::StartProcess(message));
		plugin
			.install(version, &data.paths, &client, process.deref_mut())
			.await
			.context("Failed to install plugin")?;

		let message = process
			.translate(TranslationKey::FinishInstallingPlugin)
			.to_string();
		process.display(MessageContents::Success(message));
	}

	if !files.is_empty()
		&& !data.output.prompt_yes_no(
			false,
			MessageContents::Warning(
				"Installing a plugin from a file is not verified by Nitrolaunch and could pose security risks. Please make sure you trust the plugin before installing.".into()
			)
		).await? {
			bail!("Cancelled");
		}

	for file in files {
		let path = PathBuf::from(file);
		if !path.exists() {
			bail!("Plugin file {path:?} does not exist");
		}

		let mut process = data.output.get_process();

		let message = translate!(
			process,
			StartInstallingPlugin,
			"plugin" = &path.to_string_lossy()
		);
		process.display(MessageContents::StartProcess(message));

		PluginManager::install_from_file(&path, &data.paths, process.deref_mut())
			.await
			.context("Failed to install plugin")?;

		let message = process
			.translate(TranslationKey::FinishInstallingPlugin)
			.to_string();
		process.display(MessageContents::Success(message));
	}

	Ok(())
}

async fn uninstall(data: &mut CmdData<'_>, plugin: String) -> anyhow::Result<()> {
	let Ok(result) = data
		.output
		.prompt_yes_no(
			false,
			MessageContents::Simple("Are you sure you want to delete this plugin?".into()),
		)
		.await
	else {
		return Ok(());
	};
	if !result {
		cprintln!("Keeping plugin");
		return Ok(());
	}

	PluginManager::uninstall_plugin(&plugin, &data.paths).context("Failed to remove plugin")?;

	data.output
		.display(MessageContents::Success("Plugin removed".into()));

	Ok(())
}

pub(crate) async fn update(data: &mut CmdData<'_>, plugins: Vec<String>) -> anyhow::Result<()> {
	let plugins = if plugins.is_empty() {
		let config =
			PluginManager::open_config(&data.paths).context("Failed to open plugins config")?;
		config.plugins.into_iter().collect()
	} else {
		plugins
	};

	let client = Client::new();

	let verified_list = get_verified_plugins(&client, false)
		.await
		.context("Failed to get verified plugin list")?;

	for plugin in plugins {
		let (plugin_id, version) = parse_single_versioned_string(&plugin);

		let Some(plugin) = verified_list.get(plugin_id) else {
			continue;
		};

		let mut process = data.output.get_process();

		let message = translate!(process, StartInstallingPlugin, "plugin" = plugin_id);
		process.display(MessageContents::StartProcess(message));
		plugin
			.install(version, &data.paths, &client, process.deref_mut())
			.await
			.context("Failed to install plugin")?;

		let message = process
			.translate(TranslationKey::FinishInstallingPlugin)
			.to_string();
		process.display(MessageContents::Success(message));
	}

	Ok(())
}

async fn browse(data: &mut CmdData<'_>) -> anyhow::Result<()> {
	let _ = data;

	let client = Client::new();

	let verified_list = get_verified_plugins(&client, false)
		.await
		.context("Failed to get verified plugin list")?;

	data.output
		.display(MessageContents::Header("Available plugins:".into()));
	for plugin in verified_list
		.values()
		.sorted_by_cached_key(|x| x.id.clone())
	{
		if let Some(description) = &plugin.meta.description {
			cprintln!("{}<s>{}</> - {}", HYPHEN_POINT, plugin.id, description);
		} else {
			cprintln!("{}<s>{}</>", HYPHEN_POINT, plugin.id);
		}
	}

	Ok(())
}

async fn enable(data: &mut CmdData<'_>, plugin: String) -> anyhow::Result<()> {
	PluginManager::enable_plugin(&plugin, &data.paths)?;

	data.output
		.display(MessageContents::Success("Plugin enabled".into()));

	Ok(())
}

async fn disable(data: &mut CmdData<'_>, plugin: String) -> anyhow::Result<()> {
	PluginManager::disable_plugin(&plugin, &data.paths)?;

	data.output
		.display(MessageContents::Success("Plugin disabled".into()));

	Ok(())
}

async fn edit(data: &mut CmdData<'_>, id: Option<String>) -> anyhow::Result<()> {
	let Some(id) = id else {
		return edit_plugins(data).await;
	};

	let config_path = PluginManager::get_config_path(&data.paths);
	let mut config =
		PluginManager::open_config(&data.paths).context("Failed to open plugin configuration")?;

	let default = serde_json::Value::Object(serde_json::Map::new());
	let plugin_config = config.config.get(&id).unwrap_or(&default);

	let text =
		serde_json::to_string_pretty(&plugin_config).context("Failed to serialize config")?;
	let edited = edit_temp_file(&text, &format!("Editing plugin {id}"), &data.paths)?;
	let new_config: serde_json::Value = serde_json::from_str(&edited)
		.context("Failed to serialize. Make sure your config is valid JSON")?;

	if let serde_json::Value::Object(obj) = &new_config
		&& obj.is_empty()
	{
		return Ok(());
	}

	config.config.insert(id, new_config);

	json_to_file_pretty(config_path, &config).context("Failed to write to plugin config file")?;

	data.output
		.display(MessageContents::Success("Changes saved".into()));

	Ok(())
}
