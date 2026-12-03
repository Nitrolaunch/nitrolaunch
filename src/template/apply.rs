use std::{cmp::Reverse, collections::HashMap};

use anyhow::Context;
use itertools::Itertools;
use nitro_instance::template::{ComponentApplyMode, ComponentLocation, ComponentMergeMode};
use nitro_plugin::hook::hooks::{
	ApplyComponents, ApplyComponentsArg, RemoveComponents, RemoveComponentsArg,
};
use nitro_shared::{id::TemplateID, output::NitroOutput};

use crate::{
	instance::Instance,
	io::paths::Paths,
	plugin::PluginManager,
	template::{
		Template,
		builtin::{apply_builtin_component, extract_builtin_components, remove_builtin_component},
	},
};

/// Applies and updates template components on an instance
pub async fn apply_templates(
	instance: &mut Instance,
	templates: &HashMap<TemplateID, Template>,
	plugins: &PluginManager,
	paths: &Paths,
	o: &mut impl NitroOutput,
) -> anyhow::Result<()> {
	let Some(instance_dir) = instance.dir() else {
		return Ok(());
	};
	let instance_dir = instance_dir.to_owned();
	let instance_config = instance.config().clone();
	let inst_lock = instance
		.get_lockfile(paths)
		.context("Failed to open lockfile")?;

	let storage_dir = paths.internal.join("components");
	let _ = std::fs::create_dir_all(&storage_dir);

	// TODO: Resolve subtemplates / inheritance
	let mut all_components = Vec::new();
	for template in instance.config().from.iter() {
		let template = templates
			.get(&TemplateID::from(template.clone()))
			.expect("Template should exist from config verification");

		all_components.extend(template.data.components.iter().cloned());
	}

	// First remove any components that are no longer in the templates
	let stale_components = inst_lock.get_removed_components(&all_components);
	let (builtin_stale_components, plugin_stale_components) =
		extract_builtin_components(&stale_components);
	let pretemplate_components = inst_lock.get_pretemplate_components();

	// Sort by path length to ensure deeper components are removed first
	for component in builtin_stale_components
		.into_iter()
		.sorted_by_cached_key(|c| Reverse(c.path_len()))
	{
		let pretemplate_component = pretemplate_components.iter().find(|x| *x == &component);
		remove_builtin_component(
			&component,
			pretemplate_component,
			&storage_dir,
			&instance_dir,
			ComponentLocation::Instance,
		)
		.await?;
	}
	let arg = RemoveComponentsArg {
		config: instance_config.clone(),
		components: plugin_stale_components,
		pretemplate_components: pretemplate_components.clone(),
		target_dir: instance_dir.to_string_lossy().to_string(),
		storage_dir: storage_dir.to_string_lossy().to_string(),
		apply_mode: ComponentApplyMode::Restore,
	};
	let results = plugins.call_hook(RemoveComponents, &arg, paths, o).await?;
	results.all_results(o).await?;
	// TODO: Update lockfile with successful components, handle hook errors

	// Now apply new components
	let new_components: Vec<_> = all_components
		.into_iter()
		.filter(|c| !inst_lock.has_component(c))
		.collect();
	let (builtin_components, plugin_components) = extract_builtin_components(&new_components);
	// Sort by path length to ensure shallower components are applied first
	for component in builtin_components
		.into_iter()
		.sorted_by_cached_key(|c| c.path_len())
	{
		apply_builtin_component(
			&component,
			&storage_dir,
			&instance_dir,
			ComponentApplyMode::Restore,
		)
		.await?;
	}
	let arg = ApplyComponentsArg {
		config: instance_config.clone(),
		components: plugin_components,
		source_dir: storage_dir.to_string_lossy().to_string(),
		target_dir: instance_dir.to_string_lossy().to_string(),
		apply_mode: ComponentApplyMode::Restore,
		merge_mode: ComponentMergeMode::MergeUnder,
	};
	let results = plugins.call_hook(ApplyComponents, &arg, paths, o).await?;
	results.all_results(o).await?;
	// TODO: Update lockfile with successful components, handle hook errors

	Ok(())
}
