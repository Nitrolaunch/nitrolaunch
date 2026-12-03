use std::collections::HashMap;

use anyhow::Context;
use nitro_instance::template::{ComponentApplyMode, ComponentMergeMode};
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
		builtin::{apply_builtin_component, extract_builtin_components},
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
	let mut new_components = Vec::new();
	for template in instance.config().from.iter() {
		let template = templates
			.get(&TemplateID::from(template.clone()))
			.expect("Template should exist from config verification");

		new_components.extend(
			template
				.data
				.components
				.iter()
				.filter(|component| !inst_lock.has_component(component))
				.cloned(),
		);
	}

	// First remove any components that are no longer in the templates
	let stale_components = inst_lock.get_removed_components(&new_components);
	let (builtin_stale_components, plugin_stale_components) =
		extract_builtin_components(&stale_components);
	let pretemplate_components = inst_lock.get_pretemplate_components();

	for component in builtin_stale_components {
		// remove_builtin_component
	}
	let arg = RemoveComponentsArg {
		config: instance_config.clone(),
		components: plugin_stale_components,
		pretemplate_components: pretemplate_components.clone(),
		target_dir: instance_dir.to_string_lossy().to_string(),
		apply_mode: ComponentApplyMode::Restore,
	};
	let results = plugins.call_hook(RemoveComponents, &arg, paths, o).await?;
	results.all_results(o).await?;
	// TODO: Update lockfile with successful components, handle hook errors

	// Now apply new components
	let (builtin_components, plugin_components) = extract_builtin_components(&new_components);
	for component in builtin_components {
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
