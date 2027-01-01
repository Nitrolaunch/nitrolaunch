use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nitro_instance::template::{
	ComponentContents, ComponentEditMode, ComponentInfo, ComponentLocation, TemplateComponent,
	format::ComponentFormatImpl,
};
use nitro_plugin::{
	api::executable::ExecutablePlugin,
	hook::hooks::{ApplyComponentsResult, RemoveComponentsResult},
};
use nitro_shared::{
	Side,
	versions::{MinecraftLatestVersion, MinecraftVersionDeser, VersionInfo},
};
use tokio::runtime::Runtime;

use crate::format::OptionFormat;

mod format;

fn main() -> anyhow::Result<()> {
	let mut plugin = ExecutablePlugin::from_manifest_file("options", include_str!("plugin.json"))?;
	plugin.apply_components(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			let src_side = arg.src_config.side.context("Source side missing")?;
			let dest_side = arg.dest_config.side.context("Destination side missing")?;
			let src_version_info = version_info(arg.src_config.version.as_ref());
			let dest_version_info = version_info(arg.dest_config.version.as_ref());
			let source_dir = PathBuf::from(arg.source_dir);
			let target_dir = PathBuf::from(arg.target_dir);
			let mut result = ApplyComponentsResult::default();
			let mut format = OptionFormat::new(
				src_side,
				dest_side,
				src_version_info,
				dest_version_info,
				4671,
			);

			for component in arg.components {
				if !is_option_component(&component) {
					continue;
				}
				let pretemplate = format
					.apply(&component, arg.apply_mode, &source_dir, &target_dir)
					.await?;
				result.successful_components.push(component);
				result.result_components.extend(pretemplate);
			}

			Ok(result)
		})
	})?;

	plugin.remove_components(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			let side = arg.config.side.context("Side missing")?;
			let version_info = version_info(arg.config.version.as_ref());
			let target_dir = PathBuf::from(arg.target_dir);
			let storage_dir = PathBuf::from(arg.storage_dir);
			let mut result = RemoveComponentsResult::default();
			let mut format =
				OptionFormat::new(side, side, version_info.clone(), version_info, 4671);

			for component in arg.components {
				if !is_option_component(&component) {
					continue;
				}

				let pretemplate = arg
					.pretemplate_components
					.iter()
					.find(|pretemplate| *pretemplate == &component);
				format
					.remove(
						&component,
						pretemplate,
						arg.location,
						&storage_dir,
						&target_dir,
					)
					.await?;
				result.successful_components.push(component);
			}

			Ok(result)
		})
	})?;

	plugin.discover_components(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			if arg.format != "option" {
				return Ok(Vec::new());
			}
			let side = arg.config.side.context("Instance side is unavailable")?;
			let version_info = version_info(arg.config.version.as_ref());
			let format = OptionFormat::new(side, side, version_info.clone(), version_info, 4671);
			format.discover(&arg.path, Path::new(&arg.dir)).await
		})
	})?;

	plugin.inspect_components(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			let storage_dir = PathBuf::from(arg.storage_dir);
			let mut infos = Vec::new();
			let version_info = version_info(None);
			let format = OptionFormat::new(
				Side::Client,
				Side::Client,
				version_info.clone(),
				version_info,
				4671,
			);

			for component in arg.components {
				if !is_option_component(&component) {
					continue;
				}
				let contents = format
					.get_contents(&component, "", ComponentLocation::Storage, &storage_dir)
					.await?;
				let mut info = ComponentInfo::new(component.path.clone());
				info.name = component.name.clone().or_else(|| {
					Some(if component.path.is_empty() {
						"Options".to_string()
					} else {
						component.path.clone()
					})
				});
				info.edit_mode = Some(match &contents {
					ComponentContents::Explore(_) => ComponentEditMode::Explore,
					ComponentContents::Control { .. } => ComponentEditMode::Control,
					ComponentContents::Text(_) => ComponentEditMode::Text,
				});
				info.preview = match contents {
					ComponentContents::Control { value, .. } => Some(value.to_string()),
					ComponentContents::Text(text) => Some(text),
					ComponentContents::Explore(children) => {
						let count = children.len();
						Some(format!(
							"{count} {}",
							if count == 1 { "option" } else { "options" }
						))
					}
				};
				infos.push(info);
			}

			Ok(infos)
		})
	})?;

	plugin.get_component_contents(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			if !is_option_component(&arg.component) {
				bail!("Component is not an option component");
			}
			let side = arg.config.side.unwrap_or(Side::Client);
			let version_info = version_info(arg.config.version.as_ref());
			let format = OptionFormat::new(side, side, version_info.clone(), version_info, 4671);
			format
				.get_contents(
					&arg.component,
					arg.subpath.as_deref().unwrap_or_default(),
					arg.location,
					Path::new(&arg.src_dir),
				)
				.await
		})
	})?;

	plugin.edit_component(|_, arg| {
		let runtime = Runtime::new()?;
		runtime.block_on(async move {
			if !is_option_component(&arg.component) {
				bail!("Component is not an option component");
			}
			let side = arg.config.side.unwrap_or(Side::Client);
			let version_info = version_info(arg.config.version.as_ref());
			let mut format =
				OptionFormat::new(side, side, version_info.clone(), version_info, 4671);
			format
				.edit(
					&arg.component,
					arg.subpath.as_deref().unwrap_or_default(),
					arg.edit,
					arg.location,
					Path::new(&arg.src_dir),
					arg.is_still_used,
				)
				.await
		})
	})?;

	Ok(())
}

fn is_option_component(component: &TemplateComponent) -> bool {
	component.format == "option" && component.plugin.as_deref() == Some("options")
}

fn version_info(version: Option<&MinecraftVersionDeser>) -> VersionInfo {
	let version = match version {
		Some(MinecraftVersionDeser::Version(version)) => version.to_string(),
		Some(MinecraftVersionDeser::Latest(MinecraftLatestVersion::Release)) => "latest".into(),
		Some(MinecraftVersionDeser::Latest(MinecraftLatestVersion::Snapshot)) => {
			"latest_snapshot".into()
		}
		None => String::new(),
	};
	VersionInfo {
		versions: vec![version.clone()],
		version,
	}
}
