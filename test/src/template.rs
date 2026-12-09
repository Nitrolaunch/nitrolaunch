use std::path::PathBuf;

use nitrolaunch::{
	instance_crate::template::{
		ComponentApplyMode, ComponentLocation, ComponentMergeMode, TemplateComponent,
	},
	template::builtin::{apply_builtin_component, remove_builtin_component},
};

use crate::{TestRuntime, assert_file};

pub async fn test_file_component_applies_nested_file(rt: &TestRuntime) -> anyhow::Result<()> {
	let (component, storage_dir, target_dir, destination) =
		prepare_file_component(rt, "config/nested/options.txt", "template contents", None)?;

	apply_builtin_component(
		&component,
		&storage_dir,
		&target_dir,
		ComponentApplyMode::Restore,
	)
	.await?;

	assert_file(&destination, "template contents")
}

pub async fn test_file_component_skips_existing_file(rt: &TestRuntime) -> anyhow::Result<()> {
	let (component, storage_dir, target_dir, destination) = prepare_file_component(
		rt,
		"config/options.txt",
		"template contents",
		Some("existing user contents"),
	)?;
	let component = TemplateComponent {
		merge_mode: Some(ComponentMergeMode::Skip),
		..component
	};

	apply_builtin_component(
		&component,
		&storage_dir,
		&target_dir,
		ComponentApplyMode::Restore,
	)
	.await?;

	assert_file(&destination, "existing user contents")
}

pub async fn test_file_component_removes_applied_file(rt: &TestRuntime) -> anyhow::Result<()> {
	let (component, storage_dir, target_dir, destination) =
		prepare_file_component(rt, "config/options.txt", "template contents", None)?;

	apply_builtin_component(
		&component,
		&storage_dir,
		&target_dir,
		ComponentApplyMode::Restore,
	)
	.await?;
	remove_builtin_component(
		&component,
		None,
		&storage_dir,
		&target_dir,
		ComponentLocation::Instance,
	)
	.await?;

	if destination.exists() {
		anyhow::bail!(
			"Expected component file to be removed: {}",
			destination.display()
		);
	}
	Ok(())
}

fn prepare_file_component(
	rt: &TestRuntime,
	component_path: &str,
	contents: &str,
	existing_contents: Option<&str>,
) -> anyhow::Result<(TemplateComponent, PathBuf, PathBuf, PathBuf)> {
	let hash = blake3::hash(contents.as_bytes()).to_hex().to_string();
	let component = TemplateComponent {
		path: component_path.to_owned(),
		format: "file".to_owned(),
		plugin: None,
		name: None,
		merge_mode: Some(ComponentMergeMode::Replace),
		hash,
	};

	let target_dir = rt.paths.data.join("template-instance");
	if target_dir.exists() {
		std::fs::remove_dir_all(&target_dir)?;
	}
	let destination = target_dir.join(component_path);
	if let Some(contents) = existing_contents {
		std::fs::create_dir_all(destination.parent().expect("component path has parent"))?;
		std::fs::write(&destination, contents)?;
	}

	let storage_dir = rt.paths.internal.join("components");
	let blob_path = component
		.storage_path(&storage_dir)
		.join(&component.hash[..2])
		.join(&component.hash);
	std::fs::create_dir_all(blob_path.parent().expect("blob path has parent"))?;
	std::fs::write(blob_path, contents)?;

	Ok((component, storage_dir, target_dir, destination))
}
