use std::{
	collections::HashMap,
	path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use nitro_config::{
	instance::InstanceConfig,
	template::{BASE_TEMPLATE_ID, TemplateConfig},
};
use nitro_core::io::{json_from_file, json_to_file_pretty};
use nitro_instance::template::{
	ComponentApplyMode, ComponentContents, ComponentEdit, ComponentInfo, ComponentLocation,
	ComponentMergeMode, DiscoveredComponent, TEMPLATE_DATA_JSON, TemplateComponent, TemplateData,
	format::{BUILTIN_FILE_FORMAT, BUILTIN_JSON_FORMAT, ComponentFormat},
};
use nitro_plugin::hook::hooks::{
	AddComponentFormats, ApplyComponents, ApplyComponentsArg, DiscoverComponents,
	DiscoverComponentsArg, EditComponent, EditComponentArg, GetComponentContents,
	GetComponentContentsArg, InspectComponents, InspectComponentsArg, RemoveComponents,
	RemoveComponentsArg,
};
use nitro_shared::{
	id::TemplateID,
	output::{MessageContents, NitroOutput},
};

use crate::{io::paths::Paths, plugin::PluginManager};

/// Applying and resolving templates on instances
pub mod apply;
/// Built-in template components
pub mod builtin;
/// Installing and launching proxies on templates
pub mod proxy;

/// A template loaded from configuration
pub struct Template {
	data: TemplateData,
	path: PathBuf,
	/// Consolidated configuration. Will be default until set.
	config: TemplateConfig,
}

impl Template {
	/// Gets the path to a template from the templates directory and template ID
	pub fn get_path(templates_dir: &Path, id: &str) -> PathBuf {
		templates_dir.join(id)
	}

	/// Loads a template from a path
	pub fn load(path: &Path) -> anyhow::Result<Self> {
		let data_path = path.join(TEMPLATE_DATA_JSON);
		let data: TemplateData =
			json_from_file(&data_path).context("Failed to load template data file")?;

		Ok(Self {
			data,
			path: path.to_owned(),
			config: TemplateConfig::default(),
		})
	}

	/// Reloads the template data from disk
	pub fn reload(&mut self) -> anyhow::Result<()> {
		*self = Self::load(&self.path)?;
		Ok(())
	}

	/// Saves the template to disk
	pub fn save(&self) -> anyhow::Result<()> {
		let _ = std::fs::create_dir_all(&self.path);
		let data_path = self.path.join(TEMPLATE_DATA_JSON);
		json_to_file_pretty(&data_path, &self.data).context("Failed to save template data file")
	}

	/// Edits a template's configuration and saves it to disk
	pub fn edit(
		templates_dir: &Path,
		id: &TemplateID,
		config: TemplateConfig,
	) -> anyhow::Result<()> {
		let path = Self::get_path(templates_dir, id);
		let data_path = path.join(TEMPLATE_DATA_JSON);
		let mut data: TemplateData =
			json_from_file(&data_path).context("Failed to load template data file")?;
		data.config = config;
		json_to_file_pretty(&data_path, &data)
	}

	/// Deletes a template from disk. Use with caution.
	pub fn delete(templates_dir: &Path, id: &TemplateID) -> anyhow::Result<()> {
		let path = Self::get_path(templates_dir, id);
		std::fs::remove_dir_all(&path).context("Failed to delete template directory")
	}

	/// Checks if a template exists on disk
	pub fn exists(templates_dir: &Path, id: &TemplateID) -> bool {
		Self::get_path(templates_dir, id).exists()
	}

	/// Creates a new template from data and a path
	pub fn from_data(data: TemplateData, path: PathBuf) -> Self {
		Self {
			data,
			path,
			config: TemplateConfig::default(),
		}
	}

	/// Creates a new template from a config and a path
	pub fn from_config(id: TemplateID, config: TemplateConfig, path: PathBuf) -> Self {
		let data = TemplateData {
			id,
			config,
			components: Vec::new(),
		};
		Self::from_data(data, path)
	}

	/// Gets the unique identifier for the template
	pub fn id(&self) -> &TemplateID {
		&self.data.id
	}

	/// Gets the components registered in this template
	pub fn components(&self) -> &[TemplateComponent] {
		&self.data.components
	}

	/// Gets the unconsolidated configuration for the template
	pub fn original_config(&self) -> &TemplateConfig {
		&self.data.config
	}

	/// Gets the consolidated configuration for the template
	pub fn config(&self) -> &TemplateConfig {
		&self.config
	}

	/// Sets the consolidated configuration for the template
	pub fn set_consolidated_config(&mut self, config: TemplateConfig) {
		self.config = config;
	}

	/// Adds components from this template to the provided set
	pub fn include_components(&self, components: &mut Vec<TemplateComponent>) {
		for component in &self.data.components {
			if let Some(pos) = components.iter().position(|x| x == component) {
				components[pos] = component.clone();
			} else {
				components.push(component.clone());
			}
		}
	}

	/// Recursively adds components from this template and its parent templates to the provided set
	pub fn include_components_recursive(
		&self,
		components: &mut Vec<TemplateComponent>,
		templates: &HashMap<TemplateID, Template>,
	) {
		for template_id in self.data.config.instance.from.iter() {
			if let Some(template) = templates.get(&TemplateID::from(template_id.clone())) {
				template.include_components_recursive(components, templates);
			}
		}
		self.include_components(components);
	}

	/// Includes a component from an instance in the template
	pub async fn include(
		&mut self,
		component: &TemplateComponent,
		component_format: &ComponentFormat,
		instance_dir: &Path,
		instance_config: &InstanceConfig,
		paths: &Paths,
		plugins: &PluginManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let storage_dir = paths.internal.join("components");
		let filled_component = if let Some(plugin) = &component_format.plugin {
			let arg = ApplyComponentsArg {
				components: vec![component.clone()],
				source_dir: instance_dir.to_string_lossy().to_string(),
				target_dir: storage_dir.to_string_lossy().to_string(),
				apply_mode: ComponentApplyMode::Save,
				src_config: instance_config.clone(),
				dest_config: InstanceConfig::default(),
				merge_mode: ComponentMergeMode::MergeUnder,
			};

			let result = plugins
				.call_hook_on_plugin(ApplyComponents, plugin, &arg, paths, o)
				.await?;
			let result = result.context("Plugin for this component is missing")?;
			let result = result.result(o).await?;
			if result.successful_components.is_empty() {
				bail!("Failed to apply component {component:?}");
			}
			result.result_components.into_iter().next()
		} else {
			builtin::apply_builtin_component(
				component,
				instance_dir,
				&storage_dir,
				ComponentApplyMode::Save,
			)
			.await?
		};

		let filled_component = filled_component.unwrap_or(component.clone());

		self.data.components.retain(|x| x != &filled_component);
		self.data.components.push(filled_component);

		self.save()
			.context("Failed to save template after including component")
	}

	/// Removes a component from this template.
	pub fn remove(&mut self, component: &TemplateComponent) -> anyhow::Result<()> {
		self.data.components.retain(|x| !x.fully_equal(component));
		self.save()
			.context("Failed to save template after removing component")
	}

	/// Edits a stored component and saves the updated component reference to this template.
	pub async fn edit_component(
		&mut self,
		component: &TemplateComponent,
		subpath: Option<&str>,
		edit: ComponentEdit,
		is_still_used: bool,
		paths: &Paths,
		plugins: &PluginManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<TemplateComponent> {
		let index = self
			.data
			.components
			.iter()
			.position(|registered| registered == component)
			.context("Component is not registered in this template")?;
		let storage_dir = paths.internal.join("components");
		let updated = edit_component(
			component,
			subpath,
			ComponentLocation::Storage,
			&storage_dir,
			edit,
			is_still_used,
			&InstanceConfig::default(),
			paths,
			plugins,
			o,
		)
		.await?
		.context("Editing a stored template component did not return an updated component")?;

		self.data.components[index] = updated.clone();
		self.save()
			.context("Failed to save template after editing component")?;

		Ok(updated)
	}

	/// Checks if a component is used by any template
	pub fn is_component_used(
		component: &TemplateComponent,
		templates: &HashMap<TemplateID, Template>,
		ignored_template: Option<&TemplateID>,
	) -> bool {
		for template in templates.values() {
			if ignored_template.is_some_and(|id| id == template.id()) {
				continue;
			}
			if template
				.data
				.components
				.iter()
				.any(|x| x.fully_equal(component))
			{
				return true;
			}
		}
		false
	}
}

/// Loads directory templates and migrates legacy configuration templates to disk.
pub fn load_templates(
	templates_dir: &Path,
	old_config_templates: &HashMap<TemplateID, TemplateConfig>,
	old_base_template: Option<&TemplateConfig>,
	o: &mut impl NitroOutput,
) -> anyhow::Result<HashMap<TemplateID, Template>> {
	let mut templates = HashMap::new();

	if templates_dir.exists() {
		for entry in
			std::fs::read_dir(templates_dir).context("Failed to read templates directory")?
		{
			let Ok(entry) = entry else {
				o.display(MessageContents::Warning(
					"Failed to read template entry, skipping".into(),
				));
				continue;
			};
			let Ok(file_type) = entry.file_type() else {
				o.display(MessageContents::Warning(format!(
					"Failed to get template directory entry type for {:?}, skipping",
					entry.path()
				)));
				continue;
			};
			if !file_type.is_dir() {
				continue;
			}
			let template = match Template::load(&entry.path()) {
				Ok(template) => template,
				Err(err) => {
					o.display(MessageContents::Warning(format!(
						"Failed to load template from {:?}, skipping: {:?}",
						entry.path(),
						err
					)));
					continue;
				}
			};
			templates.insert(template.id().clone(), template);
		}
	} else {
		std::fs::create_dir_all(templates_dir).context("Failed to create templates directory")?;
	}

	// Migrate old templates to new ones on disk
	let base_template_id = TemplateID::from(BASE_TEMPLATE_ID.to_string());
	let iter = old_config_templates
		.into_iter()
		.chain(old_base_template.map(|base| (&base_template_id, base)));
	for (id, config) in iter {
		let template_path = templates_dir.join(&**id);
		if !template_path.exists() {
			o.debug(MessageContents::Simple(format!(
				"Migrating old template {} to new template on disk",
				id
			)));
			let template = Template::from_config(id.clone(), config.clone(), template_path);
			template
				.save()
				.context("Failed to save migrated template")?;
			templates.insert(template.id().clone(), template);
		}
	}

	Ok(templates)
}

/// Discovers components in an instance under the given path
pub async fn discover_components(
	format: &ComponentFormat,
	path: &str,
	instance_dir: &Path,
	config: &InstanceConfig,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<Vec<DiscoveredComponent>> {
	if let Some(plugin) = &format.plugin {
		let arg = DiscoverComponentsArg {
			path: path.to_string(),
			format: format.id.clone(),
			config: config.clone(),
			dir: instance_dir.to_string_lossy().to_string(),
		};

		let result = plugins
			.call_hook_on_plugin(DiscoverComponents, plugin, &arg, paths, o)
			.await?;
		if let Some(result) = result {
			result.result(o).await
		} else {
			Ok(Vec::new())
		}
	} else {
		builtin::discover_builtin_components(&format.id, path, instance_dir).await
	}
}

/// Gets information about components from storage
pub async fn inspect_components(
	components: &[TemplateComponent],
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<Vec<ComponentInfo>> {
	let (builtin_components, plugin_components) = builtin::extract_builtin_components(components);
	let mut out = Vec::new();
	let storage_dir = paths.internal.join("components");

	for component in builtin_components {
		let info = builtin::inspect_builtin_component(&component, &storage_dir)?;
		out.push(info);
	}

	let arg = InspectComponentsArg {
		components: plugin_components,
		storage_dir: storage_dir.to_string_lossy().to_string(),
	};
	let mut results = plugins.call_hook(InspectComponents, &arg, paths, o).await?;
	while let Some(result) = results.next() {
		let result = result.result(o).await;
		match result {
			Ok(result) => out.extend(result),
			Err(e) => {
				o.display(MessageContents::Warning(format!(
					"Failed to inspect components from plugin: {:?}",
					e
				)));
			}
		}
	}

	Ok(out)
}

/// Gets a component's contents from an instance or template storage
pub async fn get_component_contents(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: nitro_instance::template::ComponentLocation,
	src_dir: &Path,
	config: &InstanceConfig,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<ComponentContents> {
	if let Some(plugin) = &component.plugin {
		let arg = GetComponentContentsArg {
			component: component.clone(),
			subpath: subpath.map(str::to_owned),
			location,
			src_dir: src_dir.to_string_lossy().to_string(),
			config: config.clone(),
		};

		let result = plugins
			.call_hook_on_plugin(GetComponentContents, plugin, &arg, paths, o)
			.await?
			.with_context(|| format!("Plugin {plugin} does not provide component contents"))?;
		result.result(o).await
	} else {
		builtin::get_component_contents(component, subpath, location, src_dir).await
	}
}

/// Edits a component in an instance or template storage
pub async fn edit_component(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: nitro_instance::template::ComponentLocation,
	src_dir: &Path,
	edit: ComponentEdit,
	is_still_used: bool,
	config: &InstanceConfig,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<Option<TemplateComponent>> {
	let updated_component = if let Some(plugin) = &component.plugin {
		let arg = EditComponentArg {
			component: component.clone(),
			subpath: subpath.map(str::to_owned),
			location,
			src_dir: src_dir.to_string_lossy().to_string(),
			edit,
			is_still_used,
			config: config.clone(),
		};

		let result = plugins
			.call_hook_on_plugin(EditComponent, plugin, &arg, paths, o)
			.await?
			.with_context(|| format!("Plugin {plugin} does not support component editing"))?;
		result.result(o).await?
	} else {
		builtin::edit_component(component, subpath, location, src_dir, edit, is_still_used).await?
	};

	Ok(match location {
		nitro_instance::template::ComponentLocation::Storage => updated_component,
		nitro_instance::template::ComponentLocation::Instance => None,
	})
}

/// Removes a component from an instance or template storage
pub async fn remove_component(
	component: &TemplateComponent,
	pretemplate_component: Option<&TemplateComponent>,
	config: &InstanceConfig,
	storage_dir: &Path,
	dest_dir: &Path,
	location: ComponentLocation,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<()> {
	if let Some(plugin) = &component.plugin {
		let arg = RemoveComponentsArg {
			config: config.clone(),
			components: vec![component.clone()],
			pretemplate_components: pretemplate_component.cloned().into_iter().collect(),
			target_dir: dest_dir.to_string_lossy().to_string(),
			storage_dir: storage_dir.to_string_lossy().to_string(),
			location,
		};

		let result = plugins
			.call_hook_on_plugin(RemoveComponents, plugin, &arg, paths, o)
			.await?
			.with_context(|| format!("Plugin {plugin} does not support component removal"))?;
		let result = result.result(o).await?;
		if !result
			.successful_components
			.iter()
			.any(|removed| removed == component)
		{
			bail!("Plugin {plugin} failed to remove component {component:?}");
		}
	} else {
		builtin::remove_builtin_component(
			component,
			pretemplate_component,
			storage_dir,
			dest_dir,
			location,
		)
		.await?;
	}

	Ok(())
}

/// Transfers components from one instance to another
pub async fn transfer_instance_components(
	components: &[TemplateComponent],
	src_dir: &Path,
	dest_dir: &Path,
	src_config: &InstanceConfig,
	dest_config: &InstanceConfig,
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<()> {
	let total_len = components.len();
	let (builtin_components, plugin_components) = builtin::extract_builtin_components(components);
	let mut successful_components = Vec::new();

	for component in builtin_components {
		match builtin::apply_builtin_component(
			&component,
			src_dir,
			dest_dir,
			ComponentApplyMode::TransferInstance,
		)
		.await
		{
			Ok(_) => successful_components.push(component),
			Err(e) => o.display(MessageContents::Error(format!(
				"Failed to transfer component {component:?}: {e:?}"
			))),
		}
	}

	if !plugin_components.is_empty() {
		let arg = ApplyComponentsArg {
			src_config: src_config.clone(),
			dest_config: dest_config.clone(),
			components: plugin_components,
			source_dir: src_dir.to_string_lossy().to_string(),
			target_dir: dest_dir.to_string_lossy().to_string(),
			apply_mode: ComponentApplyMode::TransferInstance,
			merge_mode: ComponentMergeMode::MergeUnder,
		};

		if let Ok(mut results) = plugins.call_hook(ApplyComponents, &arg, paths, o).await {
			while let Some(result) = results.next() {
				match result.result(o).await {
					Ok(result) => successful_components.extend(result.successful_components),
					Err(e) => o.display(MessageContents::Error(format!(
						"Failed to transfer components: {e:?}"
					))),
				}
			}
		}
	}

	if total_len > successful_components.len() {
		bail!(
			"Failed to transfer {} components",
			total_len - successful_components.len()
		);
	}
	Ok(())
}

/// Loads plugin and builtin component formats
pub async fn load_formats(
	paths: &Paths,
	plugins: &PluginManager,
	o: &mut impl NitroOutput,
) -> anyhow::Result<Vec<ComponentFormat>> {
	let mut formats = vec![BUILTIN_FILE_FORMAT.clone(), BUILTIN_JSON_FORMAT.clone()];

	let results = plugins
		.call_hook(AddComponentFormats, &(), paths, o)
		.await?;
	let results = results.flatten_all_results(o).await?;
	formats.extend(results);

	Ok(formats)
}

/// Gets a component format considering aliases
pub fn get_format<'a>(format: &str, formats: &'a [ComponentFormat]) -> Option<&'a ComponentFormat> {
	formats
		.iter()
		.find(|x| x.id == format || x.aliases.contains(&format.to_string()))
}
