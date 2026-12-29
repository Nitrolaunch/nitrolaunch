use anyhow::{Context, anyhow, bail};
use nitro_config::ConfigDeser;
use nitro_config::instance::InstanceConfig;
use nitro_config::package::add_or_update_package_config;
use nitro_config::template::{BASE_TEMPLATE_ID, TemplateConfig};
use nitro_config::{account::AccountConfig, package::PackageConfigDeser};
use nitro_core::io::json_to_file_pretty;
use nitro_plugin::hook::hooks::{
	SaveInstanceConfig, SaveInstanceConfigArg, SaveTemplateConfig, SaveTemplateConfigArg,
};
use nitro_shared::output::NitroOutput;
use nitro_shared::util::DeserListOrSingle;

use crate::io::paths::Paths;
use crate::plugin::PluginManager;
use crate::template::Template;
use nitro_shared::id::{InstanceID, TemplateID};

use super::Config;

impl Config {
	/// Consolidates the parents of a template into a template, saving the modified config
	pub async fn consolidate_template(
		&self,
		template_id: &TemplateID,
		paths: &Paths,
		plugins: &PluginManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let mut template = self
			.templates
			.get(template_id)
			.context("Template does not exist")?
			.config()
			.clone();
		template.instance.from = DeserListOrSingle::default();

		let modifications = vec![ConfigModification::UpdateTemplate(
			template_id.clone(),
			template,
		)];
		let mut config = Self::open(&Self::get_path(paths))?;

		apply_modifications_and_write(&mut config, modifications, paths, plugins, o).await
	}

	/// Duplicates a template into a new one
	pub async fn duplicate_template(
		&self,
		template_id: &TemplateID,
		new_template_id: &TemplateID,
		paths: &Paths,
		plugins: &PluginManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let template = self
			.templates
			.get(template_id)
			.context("Template does not exist")?
			.config()
			.clone();

		let modifications = vec![ConfigModification::AddTemplate(
			new_template_id.clone(),
			template,
		)];
		let mut config = Self::open(&Self::get_path(paths))?;

		apply_modifications_and_write(&mut config, modifications, paths, plugins, o).await
	}
}

/// A modification operation that can be applied to the config
pub enum ConfigModification {
	/// Adds a new account
	AddAccount(String, AccountConfig),
	/// Adds a new instance
	AddInstance(InstanceID, InstanceConfig),
	/// Updates config for an instance
	UpdateInstance(InstanceID, InstanceConfig),
	/// Adds a new template
	AddTemplate(TemplateID, TemplateConfig),
	/// Updates config for a template
	UpdateTemplate(InstanceID, TemplateConfig),
	/// Adds a new package to an instance
	AddPackage(InstanceID, PackageConfigDeser),
	/// Removes an account
	RemoveAccount(String),
	/// Removes an instance
	RemoveInstance(InstanceID),
	/// Removes a template
	RemoveTemplate(InstanceID),
}

/// Applies modifications to the config
pub async fn apply_modifications(
	config: &mut ConfigDeser,
	modifications: Vec<ConfigModification>,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<()> {
	for modification in modifications {
		// Existence checks
		let mut adds_new = false;
		if let ConfigModification::AddInstance(id, ..) = &modification {
			if config.instances.contains_key(id) {
				bail!("Instance {id} already exists");
			}
			adds_new = true;
		}
		if let ConfigModification::AddTemplate(id, ..) = &modification {
			if config.templates.contains_key(id)
				|| Template::exists(&paths.config.join("templates"), id)
			{
				bail!("Template {id} already exists");
			}
			adds_new = true;
		}

		match modification {
			ConfigModification::AddAccount(id, account) => {
				config.accounts.insert(id, account);
			}
			ConfigModification::AddInstance(instance_id, instance)
			| ConfigModification::UpdateInstance(instance_id, instance) => {
				if let Some(plugin) = &instance.source_plugin {
					if !adds_new && !instance.is_editable {
						bail!("Plugin instance is not editable");
					}

					let result = plugins
						.call_hook_on_plugin(
							SaveInstanceConfig,
							&plugin.clone(),
							&SaveInstanceConfigArg {
								id: instance_id.to_string(),
								config: instance,
							},
							paths,
							o,
						)
						.await?;
					if let Some(result) = result {
						result.result(o).await?;
					}
				} else {
					config.instances.insert(instance_id, instance);
				}
			}
			ConfigModification::AddTemplate(template_id, template)
			| ConfigModification::UpdateTemplate(template_id, template) => {
				if let Some(plugin) = &template.instance.source_plugin {
					if !adds_new && !template.instance.is_editable {
						bail!("Plugin template is not editable");
					}

					let result = plugins
						.call_hook_on_plugin(
							SaveTemplateConfig,
							&plugin.clone(),
							&SaveTemplateConfigArg {
								id: template_id.to_string(),
								config: template,
							},
							paths,
							o,
						)
						.await?;
					if let Some(result) = result {
						result.result(o).await?;
					}
				} else if adds_new {
					Template::from_config(
						template_id.clone(),
						template,
						Template::get_path(&paths.config.join("templates"), &template_id),
					)
					.save()?;
				} else {
					Template::edit(&paths.config.join("templates"), &template_id, template)?;
				}
			}
			ConfigModification::AddPackage(instance_id, package) => {
				let instance = config
					.instances
					.get_mut(&instance_id)
					.ok_or(anyhow!("Unknown instance '{instance_id}'"))?;
				add_or_update_package_config(&mut instance.packages, package);
			}
			ConfigModification::RemoveAccount(account) => {
				config.accounts.remove(&account);
			}
			ConfigModification::RemoveInstance(instance) => {
				config.instances.remove(&instance);
			}
			ConfigModification::RemoveTemplate(template) => {
				if *template == *BASE_TEMPLATE_ID {
					bail!("The base template cannot be deleted");
				}
				Template::delete(&paths.config.join("templates"), &template)?;
				config
					.templates
					.remove(&TemplateID::from(template.to_string()));
			}
		};
	}
	Ok(())
}

/// Applies modifications to the config and writes it to the config file
pub async fn apply_modifications_and_write(
	config: &mut ConfigDeser,
	modifications: Vec<ConfigModification>,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<()> {
	apply_modifications(config, modifications, paths, plugins, o).await?;
	let path = Config::get_path(paths);
	// Backup the contents first
	if path.exists() {
		std::fs::copy(&path, paths.config.join("nitro_write_backup.json"))
			.context("Failed to backup config")?;
	}
	json_to_file_pretty(path, config).context("Failed to write modified configuration")?;

	Ok(())
}

#[cfg(test)]
mod tests {
	use nitro_config::account::AccountVariant;
	use nitro_shared::output::NoOp;

	use super::*;

	#[tokio::test]
	async fn test_account_add_modification() {
		let mut config = ConfigDeser::default();

		let account_config = AccountConfig::Simple(AccountVariant::Demo {});

		let modifications = vec![ConfigModification::AddAccount("bob".into(), account_config)];

		let paths = Paths::new_no_create().unwrap();
		let plugins = PluginManager::new(&paths);

		apply_modifications(&mut config, modifications, &paths, &plugins, &mut NoOp)
			.await
			.unwrap();
		assert!(config.accounts.contains_key("bob"));
	}
}
