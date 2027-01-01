use std::{cmp::Reverse, collections::HashMap};

use anyhow::{Context, bail};
use nitro_config::instance::InstanceConfig;
use nitro_instance::template::{ComponentApplyMode, ComponentLocation, ComponentMergeMode};
use nitro_plugin::hook::hooks::{
	ApplyComponents, ApplyComponentsArg, RemoveComponents, RemoveComponentsArg,
};
use nitro_shared::{
	id::TemplateID,
	output::{MessageContents, NitroOutput},
};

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
	let mut inst_lock = instance
		.get_lockfile(paths)
		.context("Failed to open lockfile")?;

	let storage_dir = paths.internal.join("components");
	let _ = std::fs::create_dir_all(&storage_dir);

	let mut all_components = Vec::new();
	for template in instance.config().from.iter() {
		let template = templates
			.get(&TemplateID::from(template.clone()))
			.expect("Template should exist from config verification");
		template.include_components_recursive(&mut all_components, templates);
	}
	let all_components: Vec<_> = all_components
		.into_iter()
		.filter(|x| {
			if x.side.is_some() {
				x.side == instance.config().side
			} else {
				true
			}
		})
		.collect();

	// First remove any components that are no longer in the templates
	let stale_components = inst_lock.get_removed_components(&all_components);
	let (mut builtin_stale_components, mut plugin_stale_components) =
		extract_builtin_components(&stale_components);
	let pretemplate_components = inst_lock.get_pretemplate_components();
	// Sort by path length to ensure deeper components are removed first
	builtin_stale_components.sort_by_cached_key(|c| Reverse(c.path_len()));
	plugin_stale_components.sort_by_cached_key(|c| Reverse(c.path_len()));

	let total_len = builtin_stale_components.len() + plugin_stale_components.len();
	let mut successful_removals = Vec::new();
	for component in builtin_stale_components {
		let pretemplate_component = pretemplate_components.iter().find(|x| *x == &component);
		if let Err(e) = remove_builtin_component(
			&component,
			pretemplate_component,
			&storage_dir,
			&instance_dir,
			ComponentLocation::Instance,
		)
		.await
		{
			o.display(MessageContents::Error(format!(
				"Failed to remove component {component:?}: {e:?}"
			)));
		} else {
			successful_removals.push(component);
		}
	}
	let arg = RemoveComponentsArg {
		config: instance_config.clone(),
		components: plugin_stale_components,
		pretemplate_components: pretemplate_components.clone(),
		target_dir: instance_dir.to_string_lossy().to_string(),
		storage_dir: storage_dir.to_string_lossy().to_string(),
		location: ComponentLocation::Instance,
	};
	if let Ok(mut results) = plugins.call_hook(RemoveComponents, &arg, paths, o).await {
		while let Some(result) = results.next() {
			let result = result.result(o).await;
			match result {
				Ok(result) => successful_removals.extend(result.successful_components),
				Err(e) => o.display(MessageContents::Error(format!(
					"Failed to remove components: {e:?}"
				))),
			}
		}
	}

	// Save to lockfile and error if necessary
	for component in &successful_removals {
		inst_lock.remove_component(component);
	}
	inst_lock
		.write()
		.context("Failed to write lockfile after removing components")?;
	if total_len > successful_removals.len() {
		bail!(
			"Failed to remove {} components",
			total_len - successful_removals.len()
		);
	}

	// Now apply new components
	let new_components: Vec<_> = all_components
		.into_iter()
		.filter(|c| !inst_lock.has_exact_component(c))
		.collect();
	let (mut builtin_components, mut plugin_components) =
		extract_builtin_components(&new_components);
	// Sort by path length to ensure shallower components are applied first
	builtin_components.sort_by_cached_key(|c| c.path_len());
	plugin_components.sort_by_cached_key(|c| c.path_len());

	let total_len = builtin_components.len() + plugin_components.len();
	let mut successful_applications = Vec::new();
	let mut new_pretemplate_components = Vec::new();
	for component in builtin_components {
		let result = apply_builtin_component(
			&component,
			&storage_dir,
			&instance_dir,
			ComponentApplyMode::Restore,
		)
		.await;
		match result {
			Ok(pretemplate_component) => {
				successful_applications.push(component);
				new_pretemplate_components.extend(pretemplate_component);
			}
			Err(e) => o.display(MessageContents::Error(format!(
				"Failed to apply component {component:?}: {e:?}"
			))),
		}
	}
	let arg = ApplyComponentsArg {
		src_config: InstanceConfig::default(),
		dest_config: instance_config,
		components: plugin_components,
		source_dir: storage_dir.to_string_lossy().to_string(),
		target_dir: instance_dir.to_string_lossy().to_string(),
		apply_mode: ComponentApplyMode::Restore,
		merge_mode: ComponentMergeMode::MergeUnder,
	};
	if let Ok(mut results) = plugins.call_hook(ApplyComponents, &arg, paths, o).await {
		while let Some(result) = results.next() {
			let result = result.result(o).await;
			match result {
				Ok(result) => {
					successful_applications.extend(result.successful_components);
					new_pretemplate_components.extend(result.result_components);
				}
				Err(e) => o.display(MessageContents::Error(format!(
					"Failed to apply components: {e:?}"
				))),
			}
		}
	}

	// Save to lockfile and error if necessary
	let successful_count = successful_applications.len();
	for component in successful_applications {
		inst_lock.update_component(component);
	}
	for component in new_pretemplate_components {
		inst_lock.update_pretemplate_component(component);
	}
	inst_lock
		.write()
		.context("Failed to write lockfile after applying components")?;
	if total_len > successful_count {
		bail!(
			"Failed to apply {} components",
			total_len - successful_count
		);
	}

	Ok(())
}
