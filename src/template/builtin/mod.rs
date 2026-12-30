use std::path::Path;

use anyhow::bail;
use nitro_instance::template::{
	ComponentApplyMode, ComponentContents, ComponentEdit, ComponentInfo, ComponentLocation,
	DiscoveredComponent, TemplateComponent,
	format::{BUILTIN_FILE_FORMAT, BUILTIN_JSON_FORMAT, ComponentFormatImpl},
};

use crate::template::builtin::file::FileFormat;

mod file;
mod json;
mod structured;

pub(crate) fn extract_builtin_components(
	components: &[TemplateComponent],
) -> (Vec<TemplateComponent>, Vec<TemplateComponent>) {
	let mut builtin_components = Vec::new();
	let mut plugin_components = Vec::new();

	for component in components {
		if component.is_builtin() {
			builtin_components.push(component.clone());
		} else {
			plugin_components.push(component.clone());
		}
	}

	(builtin_components, plugin_components)
}

/// Applies a builtin component
pub async fn apply_builtin_component(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<Option<TemplateComponent>> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		FileFormat
			.apply(component, apply_mode, src_dir, dest_dir)
			.await
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::apply(component, src_dir, dest_dir, apply_mode).await
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}
}

/// Removes a builtin component
pub async fn remove_builtin_component(
	component: &TemplateComponent,
	pretemplate_component: Option<&TemplateComponent>,
	storage_dir: &Path,
	dest_dir: &Path,
	location: ComponentLocation,
) -> anyhow::Result<()> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		FileFormat
			.remove(
				component,
				pretemplate_component,
				location,
				storage_dir,
				dest_dir,
			)
			.await
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::remove(
			component,
			pretemplate_component,
			storage_dir,
			dest_dir,
			location,
		)
		.await
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}
}

/// Gets the contents of a builtin component for editing
pub async fn get_component_contents(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
) -> anyhow::Result<ComponentContents> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		FileFormat
			.get_contents(component, subpath.unwrap_or_default(), location, src_dir)
			.await
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::get_component_contents(component, subpath, location, src_dir)
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}
}

/// Edits a builtin component
pub async fn edit_component(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
	edit: ComponentEdit,
	is_still_used: bool,
) -> anyhow::Result<Option<TemplateComponent>> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		FileFormat
			.edit(
				component,
				subpath.unwrap_or_default(),
				edit,
				location,
				src_dir,
				is_still_used,
			)
			.await
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::edit_component(component, subpath, location, src_dir, edit, is_still_used)
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}
}

/// Discovers builtin components in an instance
pub async fn discover_builtin_components(
	format: &str,
	path: &str,
	dir: &Path,
) -> anyhow::Result<Vec<DiscoveredComponent>> {
	if format == BUILTIN_FILE_FORMAT.id {
		FileFormat.discover(path, dir).await
	} else if format == BUILTIN_JSON_FORMAT.id {
		json::discover_components(path, dir)
	} else {
		bail!("Unknown builtin component format: {}", format);
	}
}

/// Inspects a builtin component from storage
pub fn inspect_builtin_component(
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<ComponentInfo> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		file::inspect_component(component, storage_dir)
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::inspect_component(component, storage_dir)
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}
}
