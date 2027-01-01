use std::collections::HashMap;

use nitrolaunch::{
	instance_crate::template::{
		ComponentApplyMode, ComponentContents, ComponentEdit, ComponentLocation, ComponentMergeMode,
	},
	shared::id::TemplateID,
	template::{
		Template,
		builtin::{
			apply_builtin_component, discover_builtin_components, edit_component,
			get_component_contents, remove_builtin_component,
		},
	},
};

use crate::{TestRuntime, assert, assert_eq, assert_file, assert_file_not_exists};

use super::support::{assert_directory_contents, make_component};

pub async fn file_component_hash_is_stable(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	let contents = b"stable file component hash";
	std::fs::create_dir_all(&source)?;
	std::fs::write(source.join("options.txt"), contents)?;

	let component = make_component("options.txt", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.expect("saving a file should return its hash");
	assert_eq(
		component.hash,
		"64a4cf8e055cb3590aa7a30e39040fa49c0311eca7b7d3f84c1ea216f192723d".to_owned(),
		"file component hash remains stable",
	)
}

pub async fn file_transfer_instance(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::write(source.join("options.txt"), "source contents")?;
	std::fs::write(target.join("options.txt"), "existing contents")?;

	let component = make_component("options.txt", ComponentMergeMode::Replace, "");
	let result = apply_builtin_component(
		&component,
		&source,
		&target,
		ComponentApplyMode::TransferInstance,
	)
	.await?;

	assert(
		result.is_none(),
		"instance transfer does not produce a stored component",
	)?;
	assert_file(&target.join("options.txt"), "source contents")
}

pub async fn directory_component_hash_is_stable(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	let directory = source.join("settings");
	std::fs::create_dir_all(directory.join("nested/deeper"))?;
	std::fs::write(directory.join("root.txt"), "root settings")?;
	std::fs::write(directory.join("nested/options.txt"), "nested settings")?;
	std::fs::write(
		directory.join("nested/deeper/values.json"),
		"{\"enabled\":true}",
	)?;

	let component = make_component("settings", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.expect("saving a directory should return its hash");
	let storage_root = storage.join("builtin.file");
	let manifest = storage_root
		.join("dir")
		.join(&component.hash[..2])
		.join(&component.hash);
	let manifest_contents = std::fs::read_to_string(&manifest)?;
	for path in [
		"root.txt",
		"nested/options.txt",
		"nested/deeper/values.json",
	] {
		let hash = manifest_contents
			.lines()
			.find_map(|line| {
				line.split_once(':')
					.filter(|(subpath, _)| *subpath == path)
					.map(|(_, hash)| hash)
			})
			.ok_or_else(|| anyhow::anyhow!("Index is missing file {path}"))?;
		let blob = storage_root.join(&hash[..2]).join(hash);
		assert(
			blob.exists(),
			"directory file blob is stored by content hash",
		)?;
	}

	let repeated = apply_builtin_component(
		&make_component("settings", ComponentMergeMode::Replace, ""),
		&source,
		&storage,
		ComponentApplyMode::Save,
	)
	.await?
	.expect("saving the same directory should return its hash");
	assert_eq(
		component.hash,
		repeated.hash,
		"directory index hash remains stable",
	)
}

pub async fn directory_file_blobs_are_shared(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(source.join("first"))?;
	std::fs::create_dir_all(source.join("second"))?;
	std::fs::write(source.join("first/shared.txt"), "shared contents")?;
	std::fs::write(source.join("second/shared.txt"), "shared contents")?;
	std::fs::write(source.join("first/changed.txt"), "first version")?;
	std::fs::write(source.join("second/changed.txt"), "second version")?;

	let first = apply_builtin_component(
		&make_component("first", ComponentMergeMode::Replace, ""),
		&source,
		&storage,
		ComponentApplyMode::Save,
	)
	.await?
	.expect("saving the first directory should return its hash");
	let second = apply_builtin_component(
		&make_component("second", ComponentMergeMode::Replace, ""),
		&source,
		&storage,
		ComponentApplyMode::Save,
	)
	.await?
	.expect("saving the second directory should return its hash");

	let storage_root = storage.join("builtin.file");
	let read_file_hash = |component: &nitrolaunch::instance_crate::template::TemplateComponent,
	                      path: &str|
	 -> anyhow::Result<String> {
		let manifest = storage_root
			.join("dir")
			.join(&component.hash[..2])
			.join(&component.hash);
		let contents = std::fs::read_to_string(manifest)?;
		contents
			.lines()
			.find_map(|line| {
				line.split_once(':')
					.filter(|(subpath, _)| *subpath == path)
					.map(|(_, hash)| hash.to_owned())
			})
			.ok_or_else(|| anyhow::anyhow!("Index is missing file {path}"))
	};
	let first_shared = read_file_hash(&first, "shared.txt")?;
	let second_shared = read_file_hash(&second, "shared.txt")?;
	assert_eq(
		first_shared.clone(),
		second_shared,
		"identical file contents share one blob hash",
	)?;
	assert(
		storage_root
			.join(&first_shared[..2])
			.join(&first_shared)
			.exists(),
		"shared file blob exists",
	)?;
	assert(
		read_file_hash(&first, "changed.txt")? != read_file_hash(&second, "changed.txt")?,
		"changed files use different blobs",
	)
}

#[cfg(unix)]
pub async fn file_component_discovery_skips_symlinks(rt: &TestRuntime) -> anyhow::Result<()> {
	use std::os::unix::fs::symlink;

	let instance = rt.paths.data.join("instance");
	std::fs::create_dir_all(instance.join("settings"))?;
	std::fs::write(instance.join("options.txt"), "options")?;
	std::fs::write(instance.join("settings/config.txt"), "config")?;
	symlink(
		instance.join("missing-target"),
		instance.join("broken-link"),
	)?;

	let root = discover_builtin_components("file", "", &instance).await?;
	assert_eq(
		root.len(),
		2,
		"broken symlink is excluded from root discovery",
	)?;
	assert(
		root.iter()
			.all(|component| component.info.path != "broken-link"),
		"broken symlink is not listed",
	)?;

	let settings = discover_builtin_components("file", "settings", &instance).await?;
	assert_eq(settings.len(), 1, "nested files remain discoverable")?;
	assert_eq(
		settings[0].info.path.as_str(),
		"settings/config.txt",
		"nested file path",
	)
}

pub async fn file_merge_under_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	std::fs::write(target.join("options.txt"), "existing contents")?;
	let component = make_component("options.txt", ComponentMergeMode::MergeUnder, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.expect("saving a file should return its hash");

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_file(&target.join("options.txt"), "existing contents")?;
	assert_eq(
		original.as_ref().map(|x| x.hash.as_str()),
		Some("SKIPPED"),
		"merge-under skips existing files",
	)?;
	remove_builtin_component(
		original.as_ref().unwrap(),
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file(&target.join("options.txt"), "existing contents")
}

pub async fn file_merge_under_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	let component = make_component("options.txt", ComponentMergeMode::MergeUnder, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_file(&target.join("options.txt"), "template contents")?;
	let no_original = make_component("options.txt", ComponentMergeMode::MergeUnder, "SKIPPED");
	remove_builtin_component(
		&component,
		Some(&no_original),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.txt"))
}

pub async fn file_remove_empty_hash(rt: &TestRuntime) -> anyhow::Result<()> {
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(target.join("options.txt"), "user contents")?;

	let component = make_component("options.txt", ComponentMergeMode::MergeUnder, "");
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.txt"))
}

pub async fn file_merge_over_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	std::fs::write(target.join("options.txt"), "existing contents")?;
	let component = make_component("options.txt", ComponentMergeMode::MergeOver, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_file(&target.join("options.txt"), "template contents")?;
	assert(original.is_some(), "apply saves the existing file")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file(&target.join("options.txt"), "existing contents")
}

pub async fn file_merge_over_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	let component = make_component("options.txt", ComponentMergeMode::MergeOver, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_file(&target.join("options.txt"), "template contents")?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.txt"))
}

pub async fn file_replace_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	std::fs::write(target.join("options.txt"), "existing contents")?;
	let component = make_component("options.txt", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_file(&target.join("options.txt"), "template contents")?;
	assert(original.is_some(), "apply saves the existing file")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file(&target.join("options.txt"), "existing contents")
}

pub async fn file_replace_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	let component = make_component("options.txt", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_file(&target.join("options.txt"), "template contents")?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.txt"))
}

pub async fn file_skip_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	std::fs::write(target.join("options.txt"), "existing contents")?;
	let component = make_component("options.txt", ComponentMergeMode::Skip, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let skipped =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore)
			.await?
			.unwrap();
	assert_file(&target.join("options.txt"), "existing contents")?;
	assert_eq(
		skipped.hash.as_str(),
		"SKIPPED",
		"skip reports the existing file",
	)?;
	remove_builtin_component(
		&skipped,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file(&target.join("options.txt"), "existing contents")
}

pub async fn file_skip_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "template contents")?;
	let component = make_component("options.txt", ComponentMergeMode::Skip, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_file(&target.join("options.txt"), "template contents")?;
	let no_original = make_component("options.txt", ComponentMergeMode::Skip, "SKIPPED");
	remove_builtin_component(
		&component,
		Some(&no_original),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.txt"))
}

pub async fn directory_merge_under_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&target_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	std::fs::write(target_dir.join("shared.txt"), "existing contents")?;
	std::fs::write(target_dir.join("old.txt"), "old contents")?;
	let component = make_component("settings", ComponentMergeMode::MergeUnder, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(original.is_some(), "apply saves the existing directory")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
		]),
	)
}

pub async fn directory_merge_under_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	let component = make_component("settings", ComponentMergeMode::MergeUnder, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(&target_dir, &HashMap::new())
}

pub async fn directory_merge_over_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&target_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	std::fs::write(target_dir.join("shared.txt"), "existing contents")?;
	std::fs::write(target_dir.join("old.txt"), "old contents")?;
	let component = make_component("settings", ComponentMergeMode::MergeOver, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("old.txt", "old contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(original.is_some(), "apply saves the existing directory")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
		]),
	)
}

pub async fn directory_merge_over_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	let component = make_component("settings", ComponentMergeMode::MergeOver, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(&target_dir, &HashMap::new())
}

pub async fn directory_replace_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&target_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	std::fs::write(target_dir.join("shared.txt"), "existing contents")?;
	std::fs::write(target_dir.join("old.txt"), "old contents")?;
	let component = make_component("settings", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(original.is_some(), "apply saves the existing directory")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
		]),
	)
}

pub async fn directory_replace_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	let component = make_component("settings", ComponentMergeMode::Replace, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("new.txt", "new contents"),
		]),
	)?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(&target_dir, &HashMap::new())
}

pub async fn directory_skip_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&target_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	std::fs::write(target_dir.join("shared.txt"), "existing contents")?;
	std::fs::write(target_dir.join("old.txt"), "old contents")?;
	let component = make_component("settings", ComponentMergeMode::Skip, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let skipped =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore)
			.await?
			.unwrap();
	assert_eq(
		skipped.hash.as_str(),
		"SKIPPED",
		"skip reports the existing directory",
	)?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
		]),
	)?;
	remove_builtin_component(
		&skipped,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "existing contents"),
			("old.txt", "old contents"),
		]),
	)
}

pub async fn directory_skip_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	let source_dir = source.join("settings");
	let target_dir = target.join("settings");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source_dir.join("shared.txt"), "template contents")?;
	std::fs::write(source_dir.join("new.txt"), "new contents")?;
	let component = make_component("settings", ComponentMergeMode::Skip, "");
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.unwrap();

	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_directory_contents(
		&target_dir,
		&HashMap::from([
			("shared.txt", "template contents"),
			("new.txt", "new contents"),
		]),
	)?;
	let no_original = make_component("settings", ComponentMergeMode::Skip, "SKIPPED");
	remove_builtin_component(
		&component,
		Some(&no_original),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_directory_contents(&target_dir, &HashMap::new())
}

pub async fn edit_instance_file_component(rt: &TestRuntime) -> anyhow::Result<()> {
	let instance = rt.paths.data.join("instance");
	std::fs::create_dir_all(&instance)?;
	std::fs::write(instance.join("options.txt"), "before")?;

	let result = edit_component(
		&make_component("options.txt", ComponentMergeMode::Replace, ""),
		None,
		ComponentLocation::Instance,
		&instance,
		ComponentEdit::Text("after".into()),
		false,
	)
	.await?;

	assert(
		result.is_none(),
		"instance edits do not return a stored component",
	)?;
	assert_file(&instance.join("options.txt"), "after")
}

pub async fn edit_stored_file_component(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	let leaf = source.join("settings/nested/config.txt");
	std::fs::create_dir_all(leaf.parent().unwrap())?;
	std::fs::write(&leaf, "before")?;

	let component = make_component("settings", ComponentMergeMode::Replace, "");
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	match get_component_contents(&original, None, ComponentLocation::Storage, &storage).await? {
		ComponentContents::Explore(children) => {
			assert_eq(children.len(), 1, "stored directory has one child")?;
			assert_eq(
				children[0].path.as_str(),
				"nested",
				"child path is relative",
			)?;
		}
		_ => anyhow::bail!("Expected the stored directory to be explorable"),
	}
	match get_component_contents(
		&original,
		Some("nested"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Explore(children) => {
			assert_eq(
				children[0].path.as_str(),
				"nested/config.txt",
				"nested path",
			)?;
		}
		_ => anyhow::bail!("Expected the nested stored directory to be explorable"),
	}

	let edited = edit_component(
		&original,
		Some("nested/config.txt"),
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Text("after".into()),
		true,
	)
	.await?
	.unwrap();
	assert(
		edited.hash != original.hash,
		"stored edits return the component with its new hash",
	)?;
	match get_component_contents(
		&edited,
		Some("nested/config.txt"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Text(contents) => assert_eq(contents.as_str(), "after", "edited text"),
		_ => anyhow::bail!("Expected edited file contents to be text"),
	}?;
	match get_component_contents(
		&original,
		Some("nested/config.txt"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Text(contents) => {
			assert_eq(contents.as_str(), "before", "shared original text")
		}
		_ => anyhow::bail!("Expected original file contents to remain text"),
	}?;

	let expected_source = rt.paths.data.join("expected-source");
	let expected_leaf = expected_source.join("settings/nested/config.txt");
	std::fs::create_dir_all(expected_leaf.parent().unwrap())?;
	std::fs::write(&expected_leaf, "after")?;
	let expected = apply_builtin_component(
		&component,
		&expected_source,
		&storage,
		ComponentApplyMode::Save,
	)
	.await?
	.unwrap();
	assert_eq(
		edited.hash,
		expected.hash,
		"directory hash matches normal storage",
	)
}

pub async fn remove_stored_file_component_subpath(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	let directory = source.join("settings/nested");
	std::fs::create_dir_all(&directory)?;
	std::fs::write(directory.join("keep.txt"), "keep")?;
	std::fs::write(directory.join("remove.txt"), "remove")?;

	let component = make_component("settings", ComponentMergeMode::Replace, "");
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	let edited = edit_component(
		&original,
		Some("nested/remove.txt"),
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Remove,
		true,
	)
	.await?
	.unwrap();

	assert(
		edited.hash != original.hash,
		"removing a stored file updates the component hash",
	)?;
	match get_component_contents(
		&edited,
		Some("nested"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Explore(children) => {
			assert_eq(children.len(), 1, "one file remains in the directory")?;
			assert_eq(
				children[0].path.as_str(),
				"nested/keep.txt",
				"the remaining file is kept",
			)?;
		}
		_ => anyhow::bail!("Expected the edited directory to remain explorable"),
	}
	match get_component_contents(
		&original,
		Some("nested/remove.txt"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Text(contents) => {
			assert_eq(contents.as_str(), "remove", "shared original file remains")
		}
		_ => anyhow::bail!("Expected the original stored file to remain text"),
	}
}

pub async fn edit_stored_file_component_removes_unused_old_hash(
	rt: &TestRuntime,
) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(source.join("options.txt"), "before")?;

	let component = make_component("options.txt", ComponentMergeMode::Replace, "");
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	let old_hash = original.hash.clone();
	let old_path = original
		.storage_path(&storage)
		.join(&old_hash[..2])
		.join(&old_hash);
	assert(
		old_path.exists(),
		"old file component hash is initially stored",
	)?;

	let templates: HashMap<TemplateID, Template> = HashMap::new();
	let is_still_used = Template::is_component_used(&original, &templates, None);
	assert(
		!is_still_used,
		"is_component_used returns false for unused test component",
	)?;

	let edited = edit_component(
		&original,
		None,
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Text("after".into()),
		is_still_used,
	)
	.await?
	.unwrap();
	assert(
		edited.hash != old_hash,
		"editing creates a new component hash",
	)?;
	assert_file_not_exists(&old_path)
}
