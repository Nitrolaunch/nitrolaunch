use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, bail};
use itertools::Itertools;
use nitrolaunch::{
	config::modifications::{ConfigModification, apply_modifications_and_write},
	config_crate::{ConfigKind, instance::InstanceConfig, template::TemplateConfig},
	core::util::versions::MinecraftVersion,
	instance::update::{InstanceUpdateContext, manager::UpdateSettings},
	instance_crate::files::{InstanceSave, ServerInfo},
	io::lock::Lockfile,
	plugin_crate::hook::hooks::GetInstanceOutputResult,
	shared::{
		Side, UpdateDepth, UpdateFacets,
		id::{InstanceID, TemplateID},
		loaders::Loader,
		output::NoOp,
		util::MakeSend,
	},
};

use crate::{
	dependency::BackDependency, ops::task::Task, pages::config::ConfiguredItem, prelude::*,
	secrets::get_ms_client_id, simple_mutation, simple_query, state::BackEvent,
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FetchItems {
	back_state: Captured<BackState>,
}

impl FetchItems {
	pub fn new(back_state: BackState) -> Query<Self> {
		Query::new(
			(),
			Self {
				back_state: Captured(back_state),
			},
		)
		.stale_time(Duration::from_secs(30))
	}
}

impl QueryCapability for FetchItems {
	type Ok = InstancesAndTemplates;
	type Err = anyhow::Error;
	type Keys = ();

	fn run(&self, _: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config_with_warnings().await?;

			let instances = config
				.instances
				.values()
				.sorted_by_cached_key(|x| x.id())
				.map(|x| InstanceItemInfo {
					id: x.id().to_string(),
					ty: ConfigKind::Instance,
					name: x.config().name.clone(),
					icon: x.config().icon.clone(),
					side: Some(x.side()),
					version: Some(x.version().clone()),
					loader: Some(x.loader().clone()),
					source_plugin: x.config().source_plugin.clone(),
					is_editable: x.config().is_editable || x.config().source_plugin.is_none(),
					is_deletable: x.config().is_deletable || x.config().source_plugin.is_none(),
				});

			let templates = config
				.templates
				.iter()
				.sorted_by_cached_key(|x| x.0.clone())
				.map(|(id, x)| InstanceItemInfo {
					id: id.to_string(),
					ty: ConfigKind::Template,
					name: x.config().instance.name.clone(),
					icon: x.config().instance.icon.clone(),
					side: x.config().instance.side,
					version: x
						.config()
						.instance
						.version
						.as_ref()
						.map(MinecraftVersion::from_deser),
					loader: x
						.config()
						.client_loader()
						.or(x.config().server_loader())
						.map(|x| x.0),
					source_plugin: x.config().instance.source_plugin.clone(),
					is_editable: x.config().instance.is_editable
						|| x.config().instance.source_plugin.is_none(),
					is_deletable: x.config().instance.is_deletable
						|| x.config().instance.source_plugin.is_none(),
				});

			let base_template = InstanceItemInfo {
				id: "base".into(),
				ty: ConfigKind::BaseTemplate,
				name: Some("Base Template".into()),
				icon: None,
				side: None,
				version: None,
				loader: None,
				source_plugin: None,
				is_editable: true,
				is_deletable: false,
			};

			Ok(InstancesAndTemplates {
				instances: instances.collect(),
				templates: std::iter::once(base_template).chain(templates).collect(),
			})
		})
	}
}

/// Simple info about an instance or template
#[derive(Clone, PartialEq)]
pub struct InstanceItemInfo {
	pub id: String,
	pub ty: ConfigKind,
	pub name: Option<String>,
	pub icon: Option<String>,
	pub side: Option<Side>,
	pub version: Option<MinecraftVersion>,
	pub loader: Option<Loader>,
	pub source_plugin: Option<String>,
	pub is_editable: bool,
	pub is_deletable: bool,
}

impl InstanceItemInfo {
	pub fn get_config_item(&self) -> ConfiguredItem {
		let id = if self.ty == ConfigKind::BaseTemplate {
			None
		} else {
			Some(self.id.clone())
		};

		ConfiguredItem {
			id,
			ty: self.ty,
			is_new: false,
		}
	}

	pub fn name(&self) -> &str {
		self.name.as_deref().unwrap_or(self.id.as_str())
	}
}

#[derive(Clone, Default)]
pub struct InstancesAndTemplates {
	pub instances: Vec<InstanceItemInfo>,
	pub templates: Vec<InstanceItemInfo>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FetchInstanceConfig {
	back_state: Captured<BackState>,
}

impl FetchInstanceConfig {
	pub fn new(id: String, back_state: BackState) -> Query<Self> {
		Query::new(
			id,
			Self {
				back_state: Captured(back_state),
			},
		)
	}
}

impl QueryCapability for FetchInstanceConfig {
	type Ok = Option<InstanceConfigs>;
	type Err = anyhow::Error;
	type Keys = String;

	fn run(&self, id: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let id = id.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;

			let Some(instance) = config.instances.get(&InstanceID::from(id)) else {
				return Ok(None);
			};

			Ok(Some(InstanceConfigs {
				main: instance.config().clone(),
				no_templates: instance.original_config().clone(),
			}))
		})
	}
}

#[derive(Clone, Default)]
pub struct InstanceConfigs {
	pub main: InstanceConfig,
	pub no_templates: InstanceConfig,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FetchInstanceOrTemplateConfig {
	back_state: Captured<BackState>,
}

impl FetchInstanceOrTemplateConfig {
	pub fn new(item: ConfiguredItem, back_state: BackState) -> Query<Self> {
		Query::new(
			item,
			Self {
				back_state: Captured(back_state),
			},
		)
	}
}

impl QueryCapability for FetchInstanceOrTemplateConfig {
	type Ok = Option<InstanceOrTemplateConfigs>;
	type Err = anyhow::Error;
	type Keys = ConfiguredItem;

	fn run(&self, item: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let item = item.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;

			match item.ty {
				ConfigKind::Instance => {
					let Some(instance) = config
						.instances
						.get(&InstanceID::from(item.id.context("ID missing")?))
					else {
						return Ok(None);
					};

					Ok(Some(InstanceOrTemplateConfigs {
						main: TemplateConfig::from_instance(instance.config().clone()),
						no_templates: TemplateConfig::from_instance(
							instance.original_config().clone(),
						),
					}))
				}
				ConfigKind::Template => {
					let id = TemplateID::from(item.id.context("ID missing")?);
					let Some(template) = config.templates.get(&id) else {
						return Ok(None);
					};

					Ok(Some(InstanceOrTemplateConfigs {
						main: template.config().clone(),
						no_templates: template.original_config().clone(),
					}))
				}
				ConfigKind::BaseTemplate => Ok(Some(InstanceOrTemplateConfigs {
					main: config.base_template.clone(),
					no_templates: config.base_template.clone(),
				})),
			}
		})
	}
}

#[allow(dead_code)]
#[derive(Default, Clone)]
pub struct InstanceOrTemplateConfigs {
	pub main: TemplateConfig,
	pub no_templates: TemplateConfig,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FetchParentConfigs {
	back_state: Captured<BackState>,
}

impl FetchParentConfigs {
	pub fn new(from: Vec<String>, back_state: BackState) -> Query<Self> {
		Query::new(
			from,
			Self {
				back_state: Captured(back_state),
			},
		)
	}
}

impl QueryCapability for FetchParentConfigs {
	type Ok = Arc<[TemplateConfig]>;
	type Err = anyhow::Error;
	type Keys = Vec<String>;

	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let from = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;

			let out = from
				.iter()
				.filter_map(|x| {
					config
						.templates
						.get(&TemplateID::from(x.clone()))
						.map(|x| x.config().clone())
				})
				.collect();

			Ok(out)
		})
	}
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SaveConfig {
	back_state: Captured<BackState>,
}

#[derive(Clone, PartialEq, Hash)]
pub struct SaveConfigParams {
	pub item: ConfiguredItem,
	pub config: NotEq<TemplateConfig>,
}

impl SaveConfig {
	pub fn new(back_state: BackState) -> Self {
		Self {
			back_state: Captured(back_state),
		}
	}
}

impl MutationCapability for SaveConfig {
	type Ok = ();
	type Err = anyhow::Error;
	type Keys = SaveConfigParams;

	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let keys = keys.clone();
		let back_state = self.back_state.clone();

		query_spawn(back_state.0.clone(), async move {
			let mut raw_config = back_state.raw_config().await?;
			let modification = match keys.item.ty {
				ConfigKind::Instance if keys.item.is_new => ConfigModification::AddInstance(
					keys.item.id.unwrap().into(),
					keys.config.0.instance,
				),
				ConfigKind::Instance => ConfigModification::UpdateInstance(
					keys.item.id.unwrap().into(),
					keys.config.0.instance,
				),
				ConfigKind::Template if keys.item.is_new => {
					ConfigModification::AddTemplate(keys.item.id.unwrap().into(), keys.config.0)
				}
				ConfigKind::Template => {
					ConfigModification::UpdateTemplate(keys.item.id.unwrap().into(), keys.config.0)
				}
				ConfigKind::BaseTemplate => {
					raw_config.base_template = Some(keys.config.0);
					apply_modifications_and_write(
						&mut raw_config,
						Vec::new(),
						&back_state.paths,
						&back_state.plugins,
						&mut NoOp,
					)
					.await?;
					return Ok(());
				}
			};

			apply_modifications_and_write(
				&mut raw_config,
				vec![modification],
				&back_state.paths,
				&back_state.plugins,
				&mut NoOp,
			)
			.await?;

			Ok(())
		})
	}

	fn on_settled(
		&self,
		keys: &Self::Keys,
		_result: &Result<Self::Ok, Self::Err>,
	) -> impl Future<Output = ()> {
		async {
			invalidate_all::<FetchItems>().await;
			if let Some(id) = &keys.item.id {
				invalidate_matching::<FetchInstanceConfig>(id.clone()).await;
			}
			invalidate_matching::<FetchInstanceOrTemplateConfig>(keys.item.clone()).await;
		}
	}
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FetchInstanceOutput {
	back_state: Captured<BackState>,
}

impl FetchInstanceOutput {
	pub fn new(
		id: String,
		log_file: Option<String>,
		after: u64,
		back_state: BackState,
	) -> Query<Self> {
		Query::new(
			(id, log_file, after),
			Self {
				back_state: Captured(back_state),
			},
		)
	}
}

impl QueryCapability for FetchInstanceOutput {
	type Ok = Option<GetInstanceOutputResult>;
	type Err = anyhow::Error;
	type Keys = (String, Option<String>, u64);

	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let (id, log_file, after) = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;
			let mut output = back_state.output();
			let instance = config
				.instances
				.get(&InstanceID::from(id.clone()))
				.context("Instance not found")?;
			if let Some(log_file) = log_file {
				let contents = instance
					.get_log(
						&log_file,
						&back_state.plugins,
						&back_state.paths,
						&mut output,
					)
					.await?;
				let contents = if contents.len() > after as usize {
					&contents[after as usize..]
				} else {
					""
				};
				Ok(Some(GetInstanceOutputResult {
					output: contents.to_string(),
					process_id: 0,
				}))
			} else {
				Ok(Some(
					instance
						.get_output(after, &back_state.paths, &back_state.plugins, &mut output)
						.await?,
				))
			}
		})
	}
}

simple_query!(
	name = FetchInstanceLogs,
	ok = Arc<[String]>,
	err = anyhow::Error,
	keys = String,
	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let id = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;
			let mut o = back_state.output();
			let instance = config
				.instances
				.get(&InstanceID::from(id.clone()))
				.context("Instance not found")?;

			let logs = instance.get_logs(&back_state.plugins, &back_state.paths, &mut o).await?;

			Ok(logs.into_iter().rev().collect())
		})
	}
);

simple_mutation!(
	name = UpdateInstance,
	ok = (),
	err = anyhow::Error,
	keys = UpdateInstanceKeys,
	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let task_id = match keys.mode {
			UpdateInstanceMode::Full => Task::UpdateInstance(keys.id.clone()),
			UpdateInstanceMode::Packages => Task::UpdateInstancePackages(keys.id.clone()),
			UpdateInstanceMode::Modpack => Task::UpdateInstanceModpack(keys.id.clone()),
		};

		let facets = match keys.mode {
			UpdateInstanceMode::Full => UpdateFacets::all(),
			UpdateInstanceMode::Packages => UpdateFacets::packages(),
			UpdateInstanceMode::Modpack => UpdateFacets::modpack(),
		};
		let depth = if keys.force {
			UpdateDepth::Force
		} else {
			UpdateDepth::Full
		};

		update_instance_impl(
			self.back_state.0.clone(),
			keys.id.clone(),
			depth,
			facets,
			task_id,
		)
	}
);

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UpdateInstanceKeys {
	pub id: String,
	pub mode: UpdateInstanceMode,
	pub force: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum UpdateInstanceMode {
	Full,
	Packages,
	Modpack,
}

pub async fn update_instance_impl(
	back_state: BackState,
	instance_id: String,
	depth: UpdateDepth,
	facets: UpdateFacets,
	task_id: Task,
) -> anyhow::Result<()> {
	let mut o = back_state.output();
	o.set_task(task_id.clone());

	let back_state2 = back_state.clone();
	let task = {
		let mut config = back_state2.config().await?;
		let mut lock = Lockfile::open(&back_state2.paths).context("Failed to open lockfile")?;

		let core = config
			.get_core(
				Some(&get_ms_client_id()),
				&UpdateSettings {
					depth: UpdateDepth::Full,
					offline_auth: false,
				},
				&back_state2.client,
				&back_state2.plugins,
				&back_state2.paths,
				&mut o,
			)
			.await?;

		let instance_id = instance_id.clone();
		let paths = back_state2.paths.clone();
		async move {
			let instance_id2 = instance_id.clone();
			let Some(instance) = config.instances.get_mut(&InstanceID::from(instance_id)) else {
				bail!("Instance does not exist");
			};

			let mut ctx = InstanceUpdateContext {
				packages: &mut config.packages,
				accounts: &mut config.accounts,
				templates: &config.templates,
				plugins: &config.plugins,
				prefs: &config.prefs,
				paths: &paths,
				lock: &mut lock,
				client: &back_state2.client,
				output: &mut o,
				core: &core,
			};

			let updates_packages = facets.packages;

			instance
				.update(depth, facets, &mut ctx)
				.await
				.context("Failed to update instance")?;

			// Clear any resolution errors for this instance if we updated successfully
			if updates_packages {
				let mut data = back_state2.data();
				data.last_resolution_errors.remove(&instance_id2);
				let _ = data.write(&paths);
				let _ = back_state2.event_tx.send(BackEvent::InvalidateData);
			}

			back_state2.invalidate(BackDependency::InstanceContent(instance_id2));

			Ok(())
		}
	};

	let task = tokio::spawn(unsafe { MakeSend::new(task) });
	back_state.register_task(task_id, task);

	Ok(())
}

#[rustfmt::skip]
simple_mutation!(
	name = DeleteInstance,
	ok = (),
	err = anyhow::Error,
	keys = (String, bool),
	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let (id, unlink) = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;
			let mut o = back_state.output();
			o.set_task(Task::DeleteInstance);
			let instance = config
				.instances
				.get(&InstanceID::from(id.clone()))
				.context("Instance not found")?;
			instance
				.delete(unlink, &back_state.paths, &back_state.plugins, &mut o)
				.await
				.context("Failed to delete instance")
		})
	}
	fn on_settled(
		&self,
		_keys: &Self::Keys,
		_result: &Result<Self::Ok, Self::Err>,
	) -> impl Future<Output = ()> {
		invalidate_all::<FetchItems>()
	}
);

#[rustfmt::skip]
simple_mutation!(
	name = DeleteTemplate,
	ok = (),
	err = anyhow::Error,
	keys = String,
	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let id = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let mut raw_config = back_state.raw_config().await?;
			let mut o = back_state.output();

			apply_modifications_and_write(
				&mut raw_config,
				vec![ConfigModification::RemoveTemplate(id.into())],
				&back_state.paths,
				&back_state.plugins,
				&mut o,
			).await
		})
	}
	fn on_settled(
		&self,
		_keys: &Self::Keys,
		_result: &Result<Self::Ok, Self::Err>,
	) -> impl Future<Output = ()> {
		invalidate_all::<FetchItems>()
	}
);

simple_query!(
	name = FetchInstanceFiles,
	ok = InstanceFiles,
	err = anyhow::Error,
	keys = String,
	fn run(&self, keys: &Self::Keys) -> impl Future<Output = Result<Self::Ok, Self::Err>> {
		let back_state = self.back_state.clone();
		let id = keys.clone();

		query_spawn(back_state.0.clone(), async move {
			let config = back_state.config().await?;
			let Some(instance) = config.instances.get(&InstanceID::from(id.clone())) else {
				return Ok(InstanceFiles::default());
			};

			let saves = instance.get_saves()?;
			let screenshots = instance.get_screenshots()?;
			let servers = instance.get_servers()?;

			Ok(InstanceFiles {
				saves,
				screenshots,
				servers,
			})
		})
	}
);

#[derive(Default, Clone)]
pub struct InstanceFiles {
	pub saves: Vec<InstanceSave>,
	pub screenshots: Vec<PathBuf>,
	pub servers: Vec<ServerInfo>,
}
