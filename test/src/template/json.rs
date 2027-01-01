use std::{collections::HashMap, path::PathBuf};

use anyhow::Context;
use nitrolaunch::{
	instance_crate::template::{
		ComponentApplyMode, ComponentContents, ComponentEdit, ComponentLocation,
		ComponentMergeMode, TemplateComponent,
	},
	shared::id::TemplateID,
	template::{
		Template,
		builtin::{
			apply_builtin_component, edit_component, get_component_contents,
			remove_builtin_component,
		},
	},
};
use serde_json::{Value, json};

use crate::{TestRuntime, assert, assert_eq, assert_file_not_exists};

fn template_data() -> Value {
	json!({
		"enabled": true,
		"name": "template",
		"items": [1, {"kind": "template"}],
		"nested": {"added": 7, "shared": "template"},
		"added_scalar": 42
	})
}

fn existing_data() -> Value {
	json!({
		"enabled": false,
		"name": "existing",
		"items": [9, {"kind": "existing"}],
		"nested": {"shared": "existing", "kept": true},
		"existing_only": "keep"
	})
}

fn json_component(path: &str, merge_mode: ComponentMergeMode) -> TemplateComponent {
	TemplateComponent {
		path: path.to_owned(),
		format: "json".to_owned(),
		plugin: None,
		name: None,
		merge_mode: Some(merge_mode),
		hash: String::new(),
		side: None,
	}
}

async fn prepare_component(
	rt: &TestRuntime,
	path: &str,
	merge_mode: ComponentMergeMode,
	source_data: Value,
	target_data: Option<Value>,
) -> anyhow::Result<(PathBuf, PathBuf, TemplateComponent)> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&source_data)?,
	)?;
	if let Some(target_data) = target_data {
		std::fs::create_dir_all(&target)?;
		std::fs::write(
			target.join("options.json"),
			serde_json::to_vec_pretty(&target_data)?,
		)?;
	}

	let component = json_component(path, merge_mode);
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.context("saving a JSON component should return its hash")?;
	Ok((target, storage, component))
}

fn assert_json(path: &std::path::Path, expected: Value) -> anyhow::Result<()> {
	let actual: Value = serde_json::from_slice(&std::fs::read(path)?)?;
	if actual != expected {
		anyhow::bail!(
			"JSON at {:?} differs. Expected {expected}, got {actual}",
			path
		);
	}
	Ok(())
}

pub async fn json_component_hash_is_stable(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	let data = json!({
		"null": null,
		"boolean": true,
		"number": -17,
		"string": "root string",
		"array": [
			null,
			false,
			2.5,
			"array string",
			{"nested_object": ["nested string", {"deep_null": null}]}
		],
		"object": {
			"nested_array": [{"nested_boolean": false, "nested_number": 0}],
			"nested_object": {"nested_string": "object string", "nested_null": null}
		}
	});
	std::fs::create_dir_all(&source)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&data)?,
	)?;

	let component = json_component("options.json:", ComponentMergeMode::Replace);
	let component =
		apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
			.await?
			.context("saving a JSON component should return its hash")?;
	assert_eq(
		component.hash,
		"69865751de1cdbc2b6f217c2b30fc7b6ed1f0aee014652cfd2cd3c452ad4b22e".to_owned(),
		"JSON component hash remains stable",
	)
}

pub async fn json_transfer_instance(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let target = rt.paths.data.join("target");
	let source_data = json!({
		"settings": {"enabled": true, "shared": "source", "added": 7},
		"source_only": true
	});
	let target_data = json!({
		"settings": {"enabled": false, "shared": "target", "kept": true},
		"target_only": true
	});
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&target)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&source_data)?,
	)?;
	std::fs::write(
		target.join("options.json"),
		serde_json::to_vec_pretty(&target_data)?,
	)?;

	let component = json_component("options.json:settings", ComponentMergeMode::MergeOver);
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
	assert_json(
		&target.join("options.json"),
		json!({
			"settings": {"enabled": true, "shared": "source", "added": 7, "kept": true},
			"target_only": true
		}),
	)
}

pub async fn json_merge_under_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::MergeUnder,
		template_data(),
		Some(existing_data()),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_json(
		&target.join("options.json"),
		json!({
			"enabled": false,
			"name": "existing",
			"items": [9, {"kind": "existing"}],
			"nested": {"added": 7, "shared": "existing", "kept": true},
			"added_scalar": 42,
			"existing_only": "keep"
		}),
	)?;
	assert(original.is_some(), "apply saves the existing JSON value")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(&target.join("options.json"), existing_data())
}

pub async fn json_merge_under_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::MergeUnder,
		template_data(),
		None,
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_json(&target.join("options.json"), template_data())?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.json"))
}

pub async fn json_remove_empty_hash(rt: &TestRuntime) -> anyhow::Result<()> {
	let target = rt.paths.data.join("target");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&target)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(
		target.join("options.json"),
		serde_json::to_vec_pretty(&json!({"settings": {"enabled": true}}))?,
	)?;

	let component = json_component("options.json:", ComponentMergeMode::MergeUnder);
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.json"))
}

pub async fn json_merge_over_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::MergeOver,
		template_data(),
		Some(existing_data()),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_json(
		&target.join("options.json"),
		json!({
			"enabled": true,
			"name": "template",
			"items": [1, {"kind": "template"}],
			"nested": {"added": 7, "shared": "template", "kept": true},
			"added_scalar": 42,
			"existing_only": "keep"
		}),
	)?;
	assert(original.is_some(), "apply saves the existing JSON value")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(&target.join("options.json"), existing_data())
}

pub async fn json_merge_over_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::MergeOver,
		template_data(),
		None,
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_json(&target.join("options.json"), template_data())?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.json"))
}

pub async fn json_replace_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::Replace,
		template_data(),
		Some(existing_data()),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert_json(&target.join("options.json"), template_data())?;
	assert(original.is_some(), "apply saves the existing JSON value")?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(&target.join("options.json"), existing_data())
}

pub async fn json_replace_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::Replace,
		template_data(),
		None,
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_json(&target.join("options.json"), template_data())?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.json"))
}

pub async fn json_skip_existing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::Skip,
		template_data(),
		Some(existing_data()),
	)
	.await?;
	let skipped =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore)
			.await?
			.context("skip should report the existing JSON component")?;
	assert_json(&target.join("options.json"), existing_data())?;
	assert(
		skipped.hash == "SKIPPED",
		"skip reports the existing JSON component",
	)?;
	remove_builtin_component(
		&skipped,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(&target.join("options.json"), existing_data())
}

pub async fn json_skip_missing(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::Skip,
		template_data(),
		None,
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the target is missing",
	)?;
	assert_json(&target.join("options.json"), template_data())?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_file_not_exists(&target.join("options.json"))
}

pub async fn json_merge_over_removal_preserves_user_edits(rt: &TestRuntime) -> anyhow::Result<()> {
	let source_data = json!({
		"settings": {
			"enabled": true,
			"items": [1, 2],
			"added": 42,
			"nested": {"edited": "template", "restored": "template"}
		}
	});
	let target_data = json!({
		"outside": "keep",
		"settings": {
			"enabled": false,
			"items": [9],
			"nested": {"edited": "old", "restored": "old"},
			"untouched": true
		}
	});
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:settings",
		ComponentMergeMode::MergeOver,
		source_data,
		Some(target_data),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;

	let path = target.join("options.json");
	let mut edited: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
	edited["settings"]["enabled"] = json!("user");
	edited["settings"]["items"] = json!([7, 8]);
	edited["settings"]["added"] = json!("user");
	edited["settings"]["nested"]["edited"] = json!("user");
	edited["settings"]["user_data"] = json!({"kept": true});
	std::fs::write(&path, serde_json::to_vec_pretty(&edited)?)?;

	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(
		&path,
		json!({
			"outside": "keep",
			"settings": {
				"enabled": "user",
				"items": [7, 8],
				"added": "user",
				"nested": {"edited": "user", "restored": "old"},
				"untouched": true,
				"user_data": {"kept": true}
			}
		}),
	)
}

pub async fn json_replace_removal_preserves_user_edits(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:",
		ComponentMergeMode::Replace,
		template_data(),
		Some(existing_data()),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;

	let path = target.join("options.json");
	let mut edited: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
	edited["name"] = json!("user");
	std::fs::write(&path, serde_json::to_vec_pretty(&edited)?)?;

	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(
		&path,
		json!({
			"enabled": true,
			"name": "user",
			"items": [1, {"kind": "template"}],
			"nested": {"added": 7, "shared": "template"},
			"added_scalar": 42
		}),
	)
}

pub async fn json_replace_restores_null_pretemplate(rt: &TestRuntime) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:settings",
		ComponentMergeMode::Replace,
		json!({"settings": {"items": [1, "two"], "enabled": true}}),
		Some(json!({"settings": null, "outside": "keep"})),
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_some(),
		"JSON null is saved as a pretemplate value",
	)?;
	assert_json(
		&target.join("options.json"),
		json!({"settings": {"items": [1, "two"], "enabled": true}, "outside": "keep"}),
	)?;
	remove_builtin_component(
		&component,
		original.as_ref(),
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(
		&target.join("options.json"),
		json!({"settings": null, "outside": "keep"}),
	)
}

pub async fn json_merge_under_removes_missing_nested_selection(
	rt: &TestRuntime,
) -> anyhow::Result<()> {
	let (target, storage, component) = prepare_component(
		rt,
		"options.json:settings",
		ComponentMergeMode::MergeUnder,
		json!({"settings": {"enabled": true, "items": [1, "two"], "name": "template"}}),
		None,
	)
	.await?;
	let original =
		apply_builtin_component(&component, &storage, &target, ComponentApplyMode::Restore).await?;
	assert(
		original.is_none(),
		"apply has no backup when the JSON file is missing",
	)?;
	assert_json(
		&target.join("options.json"),
		json!({"settings": {"enabled": true, "items": [1, "two"], "name": "template"}}),
	)?;
	remove_builtin_component(
		&component,
		None,
		&storage,
		&target,
		ComponentLocation::Instance,
	)
	.await?;
	assert_json(&target.join("options.json"), json!({}))
}

pub async fn edit_instance_json_component(rt: &TestRuntime) -> anyhow::Result<()> {
	let instance = rt.paths.data.join("instance");
	std::fs::create_dir_all(&instance)?;
	std::fs::write(
		instance.join("options.json"),
		serde_json::to_vec_pretty(&json!({"settings": {"name": "before"}}))?,
	)?;
	let component = json_component("options.json:settings/name", ComponentMergeMode::Replace);
	let before =
		get_component_contents(&component, None, ComponentLocation::Instance, &instance).await?;
	match before {
		ComponentContents::Control { value, .. } => {
			assert_eq(value, json!("before"), "instance JSON value before editing")?;
		}
		_ => anyhow::bail!("Expected an instance JSON scalar to use a control"),
	}

	let result = edit_component(
		&component,
		None,
		ComponentLocation::Instance,
		&instance,
		ComponentEdit::Control(json!("after")),
		false,
	)
	.await?;
	assert(
		result.is_none(),
		"instance edits do not return a stored component",
	)?;
	assert_json(
		&instance.join("options.json"),
		json!({"settings": {"name": "after"}}),
	)
}

pub async fn edit_stored_json_component(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&json!({"settings": {"name": "before"}}))?,
	)?;
	let component = json_component("options.json:settings", ComponentMergeMode::Replace);
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	match get_component_contents(&original, None, ComponentLocation::Storage, &storage).await? {
		ComponentContents::Explore(children) => {
			assert_eq(children.len(), 1, "stored JSON object is explorable")?;
			assert_eq(children[0].path.as_str(), "name", "stored child path")?;
		}
		_ => anyhow::bail!("Expected the stored JSON object to be explorable"),
	}
	match get_component_contents(
		&original,
		Some("name"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Control { value, .. } => {
			assert_eq(value, json!("before"), "stored JSON value before editing")?;
		}
		_ => anyhow::bail!("Expected a stored JSON scalar to use a control"),
	}

	let edited = edit_component(
		&original,
		Some("name"),
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Control(json!("after")),
		false,
	)
	.await?
	.unwrap();
	assert(
		edited.hash != original.hash,
		"stored edits return the component with its new hash",
	)?;
	match get_component_contents(&edited, None, ComponentLocation::Storage, &storage).await? {
		ComponentContents::Explore(children) => {
			assert_eq(children.len(), 1, "edited JSON object remains explorable")?;
		}
		_ => anyhow::bail!("Expected the edited JSON object to remain explorable"),
	}
	match get_component_contents(&edited, Some("name"), ComponentLocation::Storage, &storage)
		.await?
	{
		ComponentContents::Control { value, .. } => {
			assert_eq(value, json!("after"), "stored JSON value after editing")
		}
		_ => anyhow::bail!("Expected the edited stored JSON scalar to use a control"),
	}
}

pub async fn remove_stored_json_component_subpath(rt: &TestRuntime) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&json!({"settings": {"name": "remove", "keep": true}}))?,
	)?;

	let component = json_component("options.json:settings", ComponentMergeMode::Replace);
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	let edited = edit_component(
		&original,
		Some("name"),
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Remove,
		true,
	)
	.await?
	.unwrap();

	assert(
		edited.hash != original.hash,
		"removing a stored JSON value updates the component hash",
	)?;
	match get_component_contents(&edited, None, ComponentLocation::Storage, &storage).await? {
		ComponentContents::Explore(children) => {
			assert_eq(children.len(), 1, "one JSON property remains")?;
			assert_eq(
				children[0].path.as_str(),
				"keep",
				"the other property is kept",
			)?;
		}
		_ => anyhow::bail!("Expected the edited JSON object to remain explorable"),
	}
	match get_component_contents(
		&original,
		Some("name"),
		ComponentLocation::Storage,
		&storage,
	)
	.await?
	{
		ComponentContents::Control { value, .. } => {
			assert_eq(value, json!("remove"), "shared original JSON value remains")
		}
		_ => anyhow::bail!("Expected the original stored JSON value to remain a control"),
	}
}

pub async fn edit_stored_json_component_removes_unused_old_hash(
	rt: &TestRuntime,
) -> anyhow::Result<()> {
	let source = rt.paths.data.join("source");
	let storage = rt.paths.data.join("storage");
	std::fs::create_dir_all(&source)?;
	std::fs::create_dir_all(&storage)?;
	std::fs::write(
		source.join("options.json"),
		serde_json::to_vec_pretty(&json!({"settings": {"name": "before"}}))?,
	)?;

	let component = json_component("options.json:settings", ComponentMergeMode::Replace);
	let original = apply_builtin_component(&component, &source, &storage, ComponentApplyMode::Save)
		.await?
		.unwrap();
	let old_hash = original.hash.clone();
	let old_bucket = storage
		.join("structured")
		.join(format!("{}.json", &old_hash[..2]));
	assert(
		old_bucket.exists(),
		"old JSON component hash is initially stored",
	)?;

	let templates: HashMap<TemplateID, Template> = HashMap::new();
	let is_still_used = Template::is_component_used(&original, &templates, None);
	assert(
		!is_still_used,
		"is_component_used returns false for unused test component",
	)?;

	let edited = edit_component(
		&original,
		Some("name"),
		ComponentLocation::Storage,
		&storage,
		ComponentEdit::Control(json!("after")),
		is_still_used,
	)
	.await?
	.unwrap();
	assert(
		edited.hash != old_hash,
		"editing creates a new component hash",
	)?;
	assert_file_not_exists(&old_bucket)
}
