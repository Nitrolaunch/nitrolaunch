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

	let component = store_file_component(
		rt,
		"options.txt",
		"template contents",
		ComponentMergeMode::Replace,
	)
	.await?;

	let template_id = TemplateID::from("apply-template");
	let template = make_template(template_id.clone(), vec![component]);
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

async fn store_file_component(
	rt: &TestRuntime,
	path: &str,
	contents: &str,
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<TemplateComponent> {
	let source_dir = rt.paths.data.join("source");
	std::fs::create_dir_all(&source_dir)?;
	std::fs::write(source_dir.join(path), contents)?;

	let storage_dir = rt.paths.internal.join("components");
	std::fs::create_dir_all(&storage_dir)?;

	let component = TemplateComponent {
		path: path.to_owned(),
		format: "file".to_owned(),
		plugin: None,
		name: None,
		merge_mode: Some(merge_mode),
		hash: String::new(),
		side: None,
	};
	Ok(apply_builtin_component(
		&component,
		&source_dir,
		&storage_dir,
		ComponentApplyMode::Save,
	)
	.await?
	.expect("saving a file component returns its stored hash"))
}

fn make_template(id: TemplateID, components: Vec<TemplateComponent>) -> Template {
	Template::from_data(
		TemplateData {
			id,
			config: TemplateConfig::default(),
			components,
		},
		PathBuf::new(),
	)
}

fn set_template_components(fixture: &mut ApplyFixture, components: Vec<TemplateComponent>) {
	let template_id = TemplateID::from("apply-template");
	fixture
		.templates
		.insert(template_id.clone(), make_template(template_id, components));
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

pub async fn apply_inherited_components(rt: &TestRuntime) -> anyhow::Result<()> {
	let instance_dir = rt.paths.data.join("instance");
	std::fs::create_dir_all(&instance_dir)?;

	let inherited_component = store_file_component(
		rt,
		"inherited.txt",
		"inherited contents",
		ComponentMergeMode::Replace,
	)
	.await?;

	let parent_id = TemplateID::from("parent-template");
	let parent = make_template(parent_id.clone(), vec![inherited_component]);

	let child_id = TemplateID::from("child-template");
	let mut child_config = TemplateConfig::default();
	child_config.instance.from = serde_json::from_value(json!(["parent-template"]))?;
	let child_template_config = child_config.clone();
	let child = Template::from_data(
		TemplateData {
			id: child_id.clone(),
			config: child_config,
			components: Vec::new(),
		},
		PathBuf::new(),
	);

	let templates = HashMap::from([(parent_id.clone(), parent), (child_id.clone(), child)]);
	let config: InstanceConfig = serde_json::from_value(json!({
		"from": &*child_id,
		"type": "client",
		"version": "1.20.1",
		"dir": instance_dir.to_string_lossy(),
	}))?;
	let instance = Instance::from_config(
		InstanceID::from("inherited-instance"),
		config,
		&HashMap::from([
			(parent_id, &TemplateConfig::default()),
			(child_id.clone(), &child_template_config),
		]),
		&rt.paths,
	)?;
	let mut instance = instance;
	let mut output = TestOutput(Vec::new());

	apply_templates(
		&mut instance,
		&templates,
		&PluginManager::new(&rt.paths),
		&rt.paths,
		&mut output,
	)
	.await?;

	assert_file(
		&instance.dir().unwrap().join("inherited.txt"),
		"inherited contents",
	)?;
	let lock = instance.get_lockfile(&rt.paths)?;
	assert_eq(
		lock.get_components().len(),
		1,
		"lock records the inherited component",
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

pub async fn apply_removes_stale_component(rt: &TestRuntime) -> anyhow::Result<()> {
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

	set_template_components(&mut fixture, Vec::new());
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	let options_path = fixture.instance.dir().unwrap().join("options.txt");
	assert_file(&options_path, "original contents")?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert(
		lock.get_components().is_empty(),
		"stale component is removed from lock",
	)?;
	assert(
		lock.get_pretemplate_components().is_empty(),
		"stale pretemplate backup is removed from lock",
	)
}

pub async fn apply_updates_component_contents(rt: &TestRuntime) -> anyhow::Result<()> {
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

	let updated_component = store_file_component(
		rt,
		"options.txt",
		"updated template contents",
		ComponentMergeMode::Replace,
	)
	.await?;
	set_template_components(&mut fixture, vec![updated_component.clone()]);
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	let options_path = fixture.instance.dir().unwrap().join("options.txt");
	assert_file(&options_path, "updated template contents")?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert_eq(
		lock.get_components().len(),
		1,
		"updated component replaces the old lock entry",
	)?;
	assert(
		lock.get_components()[0].fully_equal(&updated_component),
		"lock records the updated component",
	)?;
	assert_eq(
		lock.get_pretemplate_components().len(),
		1,
		"the original pretemplate backup remains available",
	)
}

pub async fn apply_updates_component_path(rt: &TestRuntime) -> anyhow::Result<()> {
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

	let new_component = store_file_component(
		rt,
		"new-options.txt",
		"new template contents",
		ComponentMergeMode::Replace,
	)
	.await?;
	set_template_components(&mut fixture, vec![new_component.clone()]);
	apply_templates(
		&mut fixture.instance,
		&fixture.templates,
		&fixture.plugins,
		&rt.paths,
		&mut output,
	)
	.await?;

	let instance_dir = fixture.instance.dir().unwrap();
	assert_file(&instance_dir.join("options.txt"), "original contents")?;
	assert_file(
		&instance_dir.join("new-options.txt"),
		"new template contents",
	)?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert_eq(lock.get_components().len(), 1, "only new path is recorded")?;
	assert_eq(
		lock.get_components()[0].path.as_str(),
		"new-options.txt",
		"old path is no longer recorded",
	)
}

pub async fn apply_updates_component_merge_mode(rt: &TestRuntime) -> anyhow::Result<()> {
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

	let skipped_component = store_file_component(
		rt,
		"options.txt",
		"template contents",
		ComponentMergeMode::Skip,
	)
	.await?;
	set_template_components(&mut fixture, vec![skipped_component.clone()]);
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
		"original contents",
	)?;
	let lock = fixture.instance.get_lockfile(&rt.paths)?;
	assert_eq(lock.get_components().len(), 1, "new mode is recorded")?;
	assert(
		lock.get_components()[0].fully_equal(&skipped_component),
		"the updated skip mode is applied",
	)?;
	assert_eq(
		lock.get_pretemplate_components()[0].hash.as_str(),
		"SKIPPED",
		"skip mode records that the existing destination was preserved",
	)
}
