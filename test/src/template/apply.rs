use std::{collections::HashMap, path::PathBuf};

use nitrolaunch::config_crate::{instance::InstanceConfig, template::TemplateConfig};
use nitrolaunch::{
	instance::Instance,
	instance_crate::{
		lock::InstanceLockfile,
		template::{ComponentApplyMode, ComponentMergeMode, TemplateComponent, TemplateData},
	},
	plugin::PluginManager,
	shared::{
		id::{InstanceID, TemplateID},
		output::TestOutput,
	},
	template::{Template, apply::apply_templates, builtin::apply_builtin_component},
};
use serde_json::json;

use crate::{TestRuntime, assert, assert_eq, assert_file};

struct ApplyFixture {
	instance: Instance,
	templates: HashMap<TemplateID, Template>,
	plugins: PluginManager,
}

async fn make_fixture(rt: &TestRuntime) -> anyhow::Result<ApplyFixture> {
	let instance_dir = rt.paths.data.join("instance");
	std::fs::create_dir_all(&instance_dir)?;
	std::fs::write(instance_dir.join("options.txt"), "original contents")?;

	let source_dir = rt.paths.data.join("source");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::write(source_dir.join("options.txt"), "template contents")?;

	let storage_dir = rt.paths.internal.join("components");
	std::fs::create_dir_all(&storage_dir)?;

	let component = TemplateComponent {
		path: "options.txt".to_owned(),
		format: "file".to_owned(),
		plugin: None,
		name: None,
		merge_mode: Some(ComponentMergeMode::Replace),
		hash: String::new(),
	};
	let component = apply_builtin_component(
		&component,
		&source_dir,
		&storage_dir,
		ComponentApplyMode::Save,
	)
	.await?
	.expect("saving a file component returns its stored hash");

	let template_id = TemplateID::from("apply-template");
	let template = Template::from_data(
		TemplateData {
			id: template_id.clone(),
			config: TemplateConfig::default(),
			components: vec![component],
		},
		PathBuf::new(),
	);
	let templates = HashMap::from([(template_id.clone(), template)]);

	let config: InstanceConfig = serde_json::from_value(json!({
		"from": &*template_id,
		"type": "client",
		"version": "1.20.1",
		"dir": instance_dir.to_string_lossy(),
	}))?;
	let template_config = TemplateConfig::default();
	let template_configs = HashMap::from([(template_id, &template_config)]);
	let instance = Instance::from_config(
		InstanceID::from("apply-instance"),
		config,
		&template_configs,
		&rt.paths,
	)?;

	Ok(ApplyFixture {
		instance,
		templates,
		plugins: PluginManager::new(&rt.paths),
	})
}

pub async fn apply_without_lock(rt: &TestRuntime) -> anyhow::Result<()> {
	let mut fixture = make_fixture(rt).await?;
	let lock_path =
		InstanceLockfile::get_path(fixture.instance.dir(), "apply-instance", &rt.paths.internal);
	assert(!lock_path.exists(), "instance starts without a lockfile")?;

	let mut output = TestOutput(Vec::new());
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	assert_file(
		&fixture.instance.dir().unwrap().join("options.txt"),
		"template contents",
	)?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert_eq(
		lock.get_components().len(),
		1,
		"lock records the applied component",
	)?;
	assert_eq(
		lock.get_pretemplate_components().len(),
		1,
		"lock records the original file for restoration",
	)
}

pub async fn apply_with_existing_lock(rt: &TestRuntime) -> anyhow::Result<()> {
	let mut fixture = make_fixture(rt).await?;
	let mut output = TestOutput(Vec::new());
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	let options_path = fixture.instance.dir().unwrap().join("options.txt");
	std::fs::write(&options_path, "user edit")?;
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	assert_file(&options_path, "user edit")?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert_eq(
		lock.get_components().len(),
		1,
		"existing component stays recorded",
	)
}
