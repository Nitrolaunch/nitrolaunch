use anyhow::anyhow;
use nitrolaunch::config::modifications::{ConfigModification, apply_modifications_and_write};
use nitrolaunch::config_crate::ConfigDeser;
use nitrolaunch::config_crate::instance::InstanceConfig;
use nitrolaunch::config_crate::template::TemplateConfig;
use nitrolaunch::core::util::versions::MinecraftVersion;
use nitrolaunch::plugin::PluginManager;
use nitrolaunch::shared::Side;
use nitrolaunch::shared::output::{NoOp, TestOutput};
use nitrolaunch::shared::util::DeserListOrSingle;
use nitrolaunch::shared::versions::{MinecraftLatestVersion, MinecraftVersionDeser};
use nitrolaunch::{
	config::Config, config_crate::template::BASE_TEMPLATE_ID, shared::id::TemplateID,
};

use crate::{TestRuntime, assert, assert_file, assert_file_exists};

pub async fn test_create(rt: &TestRuntime) -> anyhow::Result<()> {
	let mut o = TestOutput(Vec::new());
	rt.config_with_output(&mut o).await?;
	assert(
		o.0.is_empty(),
		&format!("Expected no warnings, got {:?}", o.0),
	)?;
	assert_file_exists(&rt.paths.config.join("nitro.json"))?;
	assert_file(
		&rt.paths.internal.join("nitro_version"),
		nitrolaunch::VERSION,
	)?;

	Ok(())
}

pub async fn test_legacy_base_migrates(rt: &TestRuntime) -> anyhow::Result<()> {
	std::fs::write(
		Config::get_path(&rt.paths),
		r#"{"base_template":{"name":"Migrated base"}}"#,
	)?;

	let config = rt.config_with_output(&mut NoOp).await?;
	let template = config
		.templates
		.get(&TemplateID::from(BASE_TEMPLATE_ID))
		.ok_or_else(|| anyhow!("Migrated base template was not loaded"))?;
	assert(
		template.original_config().instance.name.as_deref() == Some("Migrated base"),
		"Expected the legacy base template configuration to migrate",
	)?;
	assert_file_exists(&nitrolaunch::template::Template::get_path(
		&rt.paths.config.join("templates"),
		BASE_TEMPLATE_ID,
	))?;

	Ok(())
}

pub async fn test_instances_inherit_base(rt: &TestRuntime) -> anyhow::Result<()> {
	let no_parents = InstanceConfig {
		side: Some(Side::Server),
		..Default::default()
	};
	let parents = InstanceConfig {
		from: DeserListOrSingle::Single("template".into()),
		..Default::default()
	};
	let template = TemplateConfig {
		instance: InstanceConfig {
			side: Some(Side::Server),
			..Default::default()
		},
		..Default::default()
	};
	let base = TemplateConfig {
		instance: InstanceConfig {
			version: Some(MinecraftVersionDeser::Latest(
				MinecraftLatestVersion::Release,
			)),
			..Default::default()
		},
		..Default::default()
	};
	let modifications = vec![
		ConfigModification::AddInstance("no-parents".into(), no_parents),
		ConfigModification::AddInstance("parents".into(), parents),
		ConfigModification::AddTemplate("template".into(), template),
		ConfigModification::AddTemplate(BASE_TEMPLATE_ID.into(), base),
	];
	let _ = std::fs::create_dir_all(&rt.paths.config);
	apply_modifications_and_write(
		&mut ConfigDeser::default(),
		modifications,
		&rt.paths,
		&PluginManager::new(&rt.paths),
		&mut NoOp,
	)
	.await?;

	let config = rt.config().await?;

	let instance = config
		.instances
		.get("no-parents")
		.ok_or_else(|| anyhow!("Expected instance 'no-parents' to exist"))?;
	assert(
		instance.version() == &MinecraftVersion::Latest,
		"Expected instance 'no-parents' to inherit from base template",
	)?;

	let instance = config
		.instances
		.get("parents")
		.ok_or_else(|| anyhow!("Expected instance 'parents' to exist"))?;
	assert(
		instance.version() == &MinecraftVersion::Latest,
		"Expected instance 'parents' to inherit from base template",
	)?;

	Ok(())
}
