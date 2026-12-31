use std::{collections::HashMap, path::PathBuf};

use anyhow::Context;
use nitro_core::Paths;
use nitro_options::{
	Options, client::write_options_txt, read_options, server::write_server_properties,
};
use nitro_plugin::{
	api::executable::{ExecutablePlugin, HookContext},
	hook::{
		Hook,
		hooks::{AddInstanceConfigControlsResult, OnInstanceSetupResult},
	},
};
use nitro_shared::Side;

use crate::controls::{all_client_options, all_server_options, universal_options};

mod controls;
mod format;

fn main() -> anyhow::Result<()> {
	let mut plugin = ExecutablePlugin::from_manifest_file("options", include_str!("plugin.json"))?;
	plugin.on_instance_setup(|ctx, arg| {
		let Some(inst_dir) = arg.inst_dir else {
			return Ok(OnInstanceSetupResult::default());
		};

		// Consolidate the options from all the sources
		let mut keys = HashMap::new();
		if let Some(global_options) = get_global_options(&ctx)? {
			match arg.side.unwrap() {
				Side::Client => {
					if let Some(global_options) = &global_options.client {
						let global_keys =
							nitro_options::client::create_keys(global_options, &arg.version_info)
								.context("Failed to create keys for global options")?;
						keys.extend(global_keys);
					}
				}
				Side::Server => {
					if let Some(global_options) = &global_options.server {
						let global_keys =
							nitro_options::server::create_keys(global_options, &arg.version_info)
								.context("Failed to create keys for global options")?;
						keys.extend(global_keys);
					}
				}
			}
		}
		// Instance-specific
		if let Some(options) = arg.config.plugin_config.get("options") {
			// Allow templates to specify both client and server options
			let override_keys =
				if let Ok(options) = serde_json::from_value::<Options>(options.clone()) {
					match arg.side.unwrap() {
						Side::Client => nitro_options::client::create_keys(
							&options.client.unwrap_or_default(),
							&arg.version_info,
						)
						.context("Failed to create keys for override options")?,
						Side::Server => nitro_options::server::create_keys(
							&options.server.unwrap_or_default(),
							&arg.version_info,
						)
						.context("Failed to create keys for override options")?,
					}
				} else {
					match arg.side.unwrap() {
						Side::Client => {
							let options = serde_json::from_value(options.clone())?;
							nitro_options::client::create_keys(&options, &arg.version_info)
								.context("Failed to create keys for override options")?
						}
						Side::Server => {
							let options = serde_json::from_value(options.clone())?;
							nitro_options::server::create_keys(&options, &arg.version_info)
								.context("Failed to create keys for override options")?
						}
					}
				};

			keys.extend(override_keys);
		}

		// Write the options
		if !keys.is_empty() {
			match arg.side.unwrap() {
				Side::Client => {
					let options_path = PathBuf::from(inst_dir).join("options.txt");
					let paths = Paths::new()?;
					let data_version =
						nitro_core::io::minecraft::get_data_version(&arg.version_info, &paths.jars);
					write_options_txt(keys, &options_path, &data_version)
						.context("Failed to write options.txt")?;
				}
				Side::Server => {
					let options_path = PathBuf::from(inst_dir).join("server.properties");
					write_server_properties(keys, &options_path)
						.context("Failed to write server.properties")?;
				}
			}
		}

		Ok(OnInstanceSetupResult::default())
	})?;

	plugin.add_instance_config_controls(|_, _| {
		let mut out = Vec::new();

		out.extend(universal_options());

		let client = all_client_options().into_iter().map(|mut x| {
			x.id = format!("options.client.{}", x.id);
			x.side = Some(Side::Client);
			x
		});
		out.extend(client);

		let server = all_server_options().into_iter().map(|mut x| {
			x.id = format!("options.server.{}", x.id);
			x.side = Some(Side::Server);
			x
		});
		out.extend(server);

		Ok(AddInstanceConfigControlsResult { controls: out })
	})?;

	Ok(())
}

fn get_global_options<H: Hook>(ctx: &HookContext<'_, H>) -> anyhow::Result<Option<Options>> {
	let config_file = ctx.get_config_dir()?.join("options.json");
	read_options(&config_file)
}
