use std::{
	collections::HashMap,
	path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use clap::Parser;
use nitro_plugin::{
	api::executable::ExecutablePlugin,
	hook::hooks::{GetInstanceOutputResult, ReplaceInstanceLaunchResult},
};
use nitro_shared::output::{MessageContents, MessageLevel, NitroOutput, Simple};
use nitrolaunch::{
	config_crate::instance::{InstanceConfig, LaunchMode, QuickPlay},
	io::paths::Paths,
};
use serde::{Deserialize, Serialize};
use tokio::{runtime::Runtime, task::JoinSet};

use crate::{
	client::RemoteClient,
	output::RemoteOutputListener,
	server::{KeyPermission, KillInstanceRequest, LaunchRequest, UpdateRequest},
};

mod client;
mod output;
mod server;

static BASE_TEMPLATE_ID: &str = "base_template";

fn main() -> anyhow::Result<()> {
	let _ = rustls::crypto::ring::default_provider().install_default();
	let mut plugin = ExecutablePlugin::from_manifest_file("remote", include_str!("plugin.json"))?;
	plugin.add_instances(|mut ctx, _| {
		let runtime = Runtime::new()?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;

		let mut out = HashMap::new();
		for remote in plugin_config.remotes {
			if remote.disable {
				continue;
			}
			let client = RemoteClient::new(remote.clone(), &dir);
			let data = runtime.block_on(client.sync(false));
			let data = match data {
				Ok(data) => data,
				Err(e) => {
					ctx.get_output().display(MessageContents::Error(format!(
						"Failed to sync remote {}: {e:?}",
						remote.id
					)));
					continue;
				}
			};

			out.extend(data.instances.into_iter().map(|(id, mut config)| {
				process_instance_config(&mut config, &remote.id, false);
				(process_id(&id, &remote.id).into(), config)
			}));
		}

		Ok(out)
	})?;

	plugin.add_templates(|mut ctx, _| {
		let runtime = Runtime::new()?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;

		let mut out = HashMap::new();
		for remote in plugin_config.remotes {
			if remote.disable {
				continue;
			}
			let client = RemoteClient::new(remote.clone(), &dir);
			let data = runtime.block_on(client.sync(false));
			let data = match data {
				Ok(data) => data,
				Err(e) => {
					ctx.get_output().display(MessageContents::Error(format!(
						"Failed to sync remote {}: {e:?}",
						remote.id
					)));
					continue;
				}
			};

			let it = std::iter::once((BASE_TEMPLATE_ID.into(), data.base_template))
				.chain(data.templates);
			out.extend(it.map(|(id, mut config)| {
				process_instance_config(&mut config.instance, &remote.id, id == BASE_TEMPLATE_ID);
				(process_id(&id, &remote.id).into(), config)
			}));
		}

		Ok(out)
	})?;

	plugin.replace_instance_launch(|mut ctx, arg| {
		if arg.config.source_plugin.is_none_or(|x| x != "remote") {
			return Ok(None);
		}
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);

		let runtime = Runtime::new()?;
		let client = RemoteClient::new(remote, &dir);

		let request = LaunchRequest {
			instance: instance_id.into(),
			account: None,
			quick_play: QuickPlay::default(),
			offline: false,
		};
		let job_id = runtime
			.block_on(client.launch(request))
			.context("Failed to make launch request")?;

		let mut listener = RemoteOutputListener::new(job_id, client.clone());
		runtime.block_on(listener.listen(ctx.get_output()));

		Ok(Some(ReplaceInstanceLaunchResult {
			pid: None,
			stdout_path: None,
		}))
	})?;

	plugin.replace_instance_update(|mut ctx, arg| {
		if arg.config.source_plugin.is_none_or(|x| x != "remote") {
			return Ok(());
		}
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);

		let runtime = Runtime::new()?;
		let client = RemoteClient::new(remote, &dir);

		let request = UpdateRequest {
			instance: instance_id.into(),
			depth: arg.update_depth,
			update_instance: arg.update_instance,
			update_packages: arg.update_packages,
			update_modpack: arg.update_modpack,
		};
		let job_id = runtime
			.block_on(client.update(request))
			.context("Failed to make update request")?;

		let mut listener = RemoteOutputListener::new(job_id, client.clone());
		runtime.block_on(listener.listen(ctx.get_output()));

		Ok(())
	})?;

	plugin.save_instance_config(|ctx, mut arg| {
		if arg
			.config
			.source_plugin
			.as_ref()
			.is_none_or(|x| x != "remote")
		{
			return Ok(());
		}
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		unprocess_instance_config(&mut arg.config, &remote_id)?;

		let runtime = Runtime::new()?;
		runtime
			.block_on(client.configure_instance(&dir, &instance_id, &arg.config))
			.context("Failed to configure instance on remote")?;

		Ok(())
	})?;

	plugin.save_template_config(|ctx, mut arg| {
		if arg
			.config
			.instance
			.source_plugin
			.as_ref()
			.is_none_or(|x| x != "remote")
		{
			return Ok(());
		}
		let (remote_id, template_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		unprocess_instance_config(&mut arg.config.instance, &remote_id)?;

		let runtime = Runtime::new()?;
		runtime
			.block_on(async move {
				if template_id == BASE_TEMPLATE_ID {
					client.configure_base_template(&dir, &arg.config).await
				} else {
					client
						.configure_template(&dir, &template_id, &arg.config)
						.await
				}
			})
			.context("Failed to configure template on remote")?;

		Ok(())
	})?;

	plugin.kill_instance(|ctx, arg| {
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let request = KillInstanceRequest {
			instance: instance_id.into(),
			account: arg.account.map(|x| x.to_string()),
		};
		let runtime = Runtime::new()?;
		runtime
			.block_on(client.kill_instance(request))
			.context("Failed to kill instance on remote")?;

		Ok(())
	})?;

	plugin.delete_instance(|ctx, arg| {
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		runtime
			.block_on(client.delete_instance(&dir, &instance_id, arg.unlink))
			.context("Failed to delete instance on remote")?;

		Ok(())
	})?;

	plugin.delete_template(|ctx, arg| {
		let (remote_id, template_id) = parse_id(&arg.id).context("Invalid remote template ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		runtime
			.block_on(client.delete_template(&dir, &template_id))
			.context("Failed to delete template on remote")?;

		Ok(())
	})?;

	plugin.get_instance_output(|ctx, arg| {
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		let output = runtime
			.block_on(client.get_instance_output(&instance_id, arg.after))
			.context("Failed to get instance output on remote")?;

		Ok(GetInstanceOutputResult {
			output: output.output,
			process_id: output.process_id,
		})
	})?;

	plugin.send_instance_input(|ctx, arg| {
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		runtime
			.block_on(client.send_instance_input(&instance_id, &arg.input))
			.context("Failed to send instance input on remote")?;

		Ok(())
	})?;

	plugin.get_instance_logs(|ctx, arg| {
		let (remote_id, instance_id) = parse_id(&arg.id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		let logs = runtime
			.block_on(client.get_instance_logs(&instance_id))
			.context("Failed to get instance logs on remote")?;

		Ok(logs)
	})?;

	plugin.get_instance_log(|ctx, arg| {
		let (remote_id, instance_id) =
			parse_id(&arg.instance_id).context("Invalid remote instance ID")?;
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let remote = plugin_config
			.remotes
			.into_iter()
			.find(|x| x.id == remote_id)
			.context("Remote does not exist")?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let client = RemoteClient::new(remote, &dir);

		let runtime = Runtime::new()?;
		let log = runtime
			.block_on(client.get_instance_log(&instance_id, &arg.log_id))
			.context("Failed to get instance log on remote")?;

		Ok(log)
	})?;

	plugin.get_instance_status(|ctx, arg| {
		if !arg.remote {
			return Ok(Vec::new());
		}

		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let dir = get_dir(&ctx.get_data_dir()?);
		let runtime = Runtime::new()?;
		let out = runtime.block_on(async move {
			let mut tasks = JoinSet::new();
			for remote in plugin_config.remotes {
				if remote.disable {
					continue;
				}
				let remote_id = remote.id.clone();
				let client = RemoteClient::new(remote, &dir);
				tasks.spawn(async move {
					let mut running_instances = client.get_running_instances().await?;
					for instance in &mut running_instances {
						instance.id = process_id(&instance.id, &remote_id);
						instance.is_remote = true;
					}
					Ok::<_, anyhow::Error>(running_instances)
				});
			}
			let mut out = Vec::new();
			while let Some(result) = tasks.join_next().await {
				if let Ok(Ok(instances)) = result {
					out.extend(instances);
				}
			}

			out
		});

		Ok(out)
	})?;

	plugin.sync(|mut ctx, _| {
		let plugin_config = parse_plugin_config(ctx.get_custom_config())?;
		let dir = get_dir(&ctx.get_data_dir()?);

		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			let mut tasks = JoinSet::new();
			for remote in plugin_config.remotes {
				if remote.disable {
					continue;
				}
				let remote_id = remote.id.clone();
				let client = RemoteClient::new(remote, &dir);
				tasks.spawn(async move {
					let result = client.sync(true).await;
					(remote_id, result)
				});
			}
			while let Some(result) = tasks.join_next().await {
				let (remote_id, result) = result?;
				if let Err(e) = result {
					ctx.get_output().display(MessageContents::Error(format!(
						"Failed to synchronize with remote {remote_id}: {e}",
					)));
				}
			}

			Ok::<(), anyhow::Error>(())
		})?;

		Ok(())
	})?;

	plugin.subcommand(|ctx, arg| {
		let Some(subcommand) = arg.args.first() else {
			return Ok(());
		};
		if subcommand != "remote" && subcommand != "rem" {
			return Ok(());
		}
		// Trick the parser to give it the right bin name
		let it = std::iter::once(format!("nitro {subcommand}")).chain(arg.args.into_iter().skip(1));
		let cli = Cli::parse_from(it);

		let runtime = Runtime::new()?;
		let mut o = Simple(MessageLevel::Important);
		let dir = get_dir(&ctx.get_data_dir()?);

		match cli.subcommand {
			Subcommand::Start => {
				let paths = Paths::new_no_create()?;
				runtime.block_on(server::run(&paths, &mut o))?;
			}
			Subcommand::Key { subcommand } => match subcommand {
				KeySubcommand::List => {
					let settings = server::RemoteSettings::open(&dir).unwrap_or_default();
					for key in settings.keys() {
						let perms = if key.permissions.is_empty() {
							"all".to_string()
						} else {
							key.permissions
								.iter()
								.map(|p| p.to_string())
								.collect::<Vec<_>>()
								.join(", ")
						};
						o.display(MessageContents::list_item(MessageContents::property(
							&key.id,
							perms.into(),
						)));
					}
				}
				KeySubcommand::Add { id, permissions } => {
					let mut settings = server::RemoteSettings::open(&dir).unwrap_or_default();
					settings.add_key(id, permissions);
					settings.save(&dir)?;
					o.display(MessageContents::Success(format!(
						"Added key. View its key string with the `key show` command."
					)));
				}
				KeySubcommand::Grant { id, permissions } => {
					let mut settings = server::RemoteSettings::open(&dir).unwrap_or_default();
					settings.grant_to_key(&id, permissions);
					settings.save(&dir)?;
					o.display(MessageContents::Success(format!(
						"Granted permissions to key {id}"
					)));
				}
				KeySubcommand::Revoke { id, permissions } => {
					let mut settings = server::RemoteSettings::open(&dir).unwrap_or_default();
					settings.revoke_from_key(&id, permissions);
					settings.save(&dir)?;
					o.display(MessageContents::Success(format!(
						"Revoked permissions from key {id}"
					)));
				}
				KeySubcommand::Show { id } => {
					let settings = server::RemoteSettings::open(&dir).unwrap_or_default();
					if let Some(key_str) = settings.show_key(&id) {
						o.display(MessageContents::Success(format!(
							"Key string for key {id}: {key_str}"
						)));
					} else {
						o.display(MessageContents::Error(format!(
							"Key with ID {id} not found"
						)));
					}
				}
			},
			Subcommand::Sync { remote } => {
				let dir = get_dir(&ctx.get_data_dir()?);
				let plugin_config = parse_plugin_config(ctx.get_custom_config())?;

				let remotes = if let Some(remote) = remote {
					vec![remote]
				} else {
					plugin_config
						.remotes
						.iter()
						.filter(|x| !x.disable)
						.map(|x| x.id.clone())
						.collect()
				};

				for remote in remotes {
					let remote = plugin_config
						.remotes
						.iter()
						.find(|x| x.id == remote)
						.context("Remote does not exist")?;
					let client = RemoteClient::new(remote.clone(), &dir);

					o.start_process();
					o.display(MessageContents::StartProcess(format!(
						"Synchronizing with remote {}",
						remote.id
					)));
					runtime.block_on(client.sync(true))?;
					o.display(MessageContents::Success(format!(
						"Configuration synchronized with {}",
						remote.id
					)));
					o.end_process();
				}
			}
			Subcommand::SetPort { port } => {
				let mut settings = server::RemoteSettings::open(&dir).unwrap_or_default();
				settings.set_port(port);
				settings.save(&dir)?;
				o.display(MessageContents::Success(format!("Port set to {}", port)));
			}
		}

		Ok(())
	})?;

	Ok(())
}

#[derive(clap::Parser)]
struct Cli {
	#[command(subcommand)]
	subcommand: Subcommand,
}

#[derive(Debug, clap::Subcommand)]
enum Subcommand {
	#[command(about = "Start the remote management server")]
	Start,
	#[command(about = "Manage remote access keys")]
	Key {
		#[command(subcommand)]
		subcommand: KeySubcommand,
	},
	#[command(about = "Synchronize configuration with a remote server")]
	Sync {
		/// The remote to synchronize
		remote: Option<String>,
	},
	#[command(about = "Set the port for the remote control server")]
	SetPort {
		/// The port to use for the remote control server
		port: u16,
	},
}

#[derive(Debug, clap::Subcommand)]
enum KeySubcommand {
	#[command(about = "List all remote access keys")]
	#[command(alias = "ls")]
	List,
	#[command(about = "Add a new remote access key to the server")]
	Add {
		/// A unique identifier for the key. Used to reference the key later.
		id: String,
		/// The permissions for the key. Can be any of 'query', 'run', 'edit', 'update', or 'delete'. Leave empty to allow all permissions.
		permissions: Vec<KeyPermission>,
	},
	#[command(about = "Add permissions to an existing key")]
	Grant {
		/// The key to modify
		id: String,
		/// The permissions to add to the key. Can be any of 'query', 'run', 'edit', 'update', or 'delete'
		permissions: Vec<KeyPermission>,
	},
	#[command(about = "Remove permissions from an existing key")]
	Revoke {
		/// The key to modify
		id: String,
		/// The permissions to remove from the key. Can be any of 'query', 'run', 'edit', 'update', or 'delete'
		permissions: Vec<KeyPermission>,
	},
	#[command(about = "Show the secret key string for the given key")]
	Show {
		/// The key to show
		id: String,
	},
}

pub fn get_dir(data_dir: &Path) -> PathBuf {
	data_dir.join("internal/remote")
}

fn parse_plugin_config(config: Option<&str>) -> anyhow::Result<PluginConfig> {
	if let Some(config) = config {
		serde_json::from_str(config).context("Failed to parse config")
	} else {
		Ok(PluginConfig::default())
	}
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct PluginConfig {
	remotes: Vec<client::RemoteSettings>,
}

fn process_instance_config(config: &mut InstanceConfig, remote_id: &str, is_base_template: bool) {
	config
		.from
		.iter_mut()
		.for_each(|x| *x = process_id(x, remote_id));
	if !is_base_template {
		config
			.from
			.push_front(process_id(BASE_TEMPLATE_ID, remote_id));
	}

	config.source_plugin = Some("remote".into());
	config.custom_logging_plugin = Some("remote".into());
	config.dir = Some("none".into());
	config.launch_mode = LaunchMode::Wait;
	config.is_editable = true;
	config.is_remote = true;
}

fn unprocess_instance_config(config: &mut InstanceConfig, remote_id: &str) -> anyhow::Result<()> {
	let mut invalid_from_found = false;
	config.from = config
		.from
		.iter()
		.filter_map(|x| {
			if let Some((remote, id)) = parse_id(x) {
				if remote == remote_id {
					Some(id.into())
				} else {
					invalid_from_found = true;
					None
				}
			} else {
				invalid_from_found = true;
				None
			}
		})
		.filter(|x| x != BASE_TEMPLATE_ID)
		.collect();
	if invalid_from_found {
		bail!("Configuration cannot derive from templates not on the same remote server");
	}

	config.source_plugin = None;
	config.custom_logging_plugin = None;
	config.dir = None;
	config.launch_mode = LaunchMode::Normal;
	config.is_editable = false;
	config.is_remote = false;

	Ok(())
}

fn process_id(id: &str, remote_id: &str) -> String {
	format!("{remote_id}:{id}")
}

fn parse_id(id: &str) -> Option<(&str, &str)> {
	id.split_once(':')
}
