use std::path::Path;

use anyhow::bail;
use nitro_instance::template::{
	BUILTIN_FILE_FORMAT, BUILTIN_JSON_FORMAT, ComponentApplyMode, TemplateComponent,
};

mod file;
mod json;

pub fn extract_builtin_components(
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
) -> anyhow::Result<()> {
	debug_assert_eq!(component.plugin, None);

	if component.format == BUILTIN_FILE_FORMAT.id {
		file::apply_file(component, src_dir, dest_dir, apply_mode).await?;
	} else if component.format == BUILTIN_JSON_FORMAT.id {
		json::apply_json(component, src_dir, dest_dir, apply_mode).await?;
	} else {
		bail!("Unknown builtin component format: {}", component.format);
	}

	Ok(())
}
