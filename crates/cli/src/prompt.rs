use std::{fmt::Display, time::Duration};

use anyhow::Context;
use crossterm::event::{self, KeyEvent};
use inquire::{
	MultiSelect, Select, Text,
	validator::{ErrorMessage, StringValidator, Validation},
};
use itertools::Itertools;
use nitrolaunch::{
	config::Config,
	config_crate::instance::is_valid_instance_id,
	core::{account::AccountID, util::versions::MinecraftVersion},
	io::paths::Paths,
	plugin::PluginManager,
	plugin_crate::hook::hooks::AddSupportedLoaders,
	shared::{
		Side,
		id::{InstanceID, TemplateID},
		loaders::Loader,
		output::NoOp,
	},
};

/// Pick which instance to use if the user has not selected one
pub fn pick_instance(instance: Option<String>, config: &Config) -> anyhow::Result<InstanceID> {
	if let Some(instance) = instance {
		Ok(instance.into())
	} else {
		let options = config.instances.keys().sorted().collect();
		let selection = Select::new("Choose an instance", options)
			.prompt()
			.context("Prompt failed")?;

		Ok(selection.to_owned())
	}
}

/// Pick which instances to use
pub fn pick_instances(config: &Config) -> anyhow::Result<Vec<InstanceID>> {
	let options = config.instances.keys().sorted().cloned().collect();

	MultiSelect::new("Choose instances", options)
		.prompt()
		.context("Prompt failed")
}

/// Pick templates to inherit from
pub fn pick_templates_to_inherit(config: &Config) -> anyhow::Result<Vec<String>> {
	let options: Vec<_> = config
		.templates
		.keys()
		.map(ToString::to_string)
		.sorted()
		.collect();
	if options.is_empty() {
		return Ok(Vec::new());
	}

	MultiSelect::new("Choose templates to inherit from", options)
		.prompt()
		.context("Prompt failed")
}

/// Pick which template to use
pub fn pick_template(template: Option<String>, config: &Config) -> anyhow::Result<TemplateID> {
	if let Some(template) = template {
		Ok(template.into())
	} else {
		let options = config.templates.keys().sorted().collect();
		let selection = Select::new("Choose a template", options)
			.prompt()
			.context("Prompt failed")?;

		Ok(selection.to_owned())
	}
}

/// Pick which account to use if the user has not selected one
pub fn pick_account(account: Option<String>, config: &Config) -> anyhow::Result<AccountID> {
	if let Some(account) = account {
		Ok(account.into())
	} else {
		let options = config
			.accounts
			.iter_accounts()
			.map(|x| x.0)
			.sorted()
			.collect();
		let selection = Select::new("Choose an account", options)
			.prompt()
			.context("Prompt failed")?;

		Ok(selection.clone())
	}
}

/// Pick which side to use if the user has not selected one
pub fn pick_side(side: Option<Side>) -> anyhow::Result<Side> {
	if let Some(side) = side {
		Ok(side)
	} else {
		Select::new("Choose a side", vec![Side::Client, Side::Server])
			.prompt()
			.context("Prompt failed")
	}
}

/// Pick a side, optionally allowing it to be inherited
pub fn pick_optional_side(allow_inherit: bool) -> anyhow::Result<Option<Side>> {
	prompt_optional("Choose a side", [Side::Client, Side::Server], allow_inherit)
}

/// Pick a Minecraft version, optionally allowing it to be inherited
pub async fn pick_optional_minecraft_version(
	versions: &[String],
	allow_inherit: bool,
) -> anyhow::Result<Option<MinecraftVersion>> {
	let versions = versions
		.iter()
		.map(|x| MinecraftVersion::Version(x.clone().into()));
	let mut all_versions = vec![MinecraftVersion::Latest, MinecraftVersion::LatestSnapshot];
	all_versions.extend(versions.rev());

	prompt_optional("Choose a Minecraft version", all_versions, allow_inherit)
}

/// Pick a loader, optionally allowing it to be inherited
pub async fn pick_optional_loader(
	allow_inherit: bool,
	side: Option<Side>,
	plugins: &PluginManager,
	paths: &Paths,
) -> anyhow::Result<Option<Loader>> {
	let new_loaders = plugins
		.call_hook(AddSupportedLoaders, &(), paths, &mut NoOp)
		.await
		.context("Failed to add loaders")?
		.flatten_all_results(&mut NoOp)
		.await?;

	let mut loaders = vec![Loader::Vanilla];
	loaders.extend(new_loaders);
	if let Some(side) = side {
		loaders.retain(|loader| match side {
			Side::Client => loader.is_client(),
			Side::Server => loader.is_server(),
		});
	}

	prompt_optional(
		"Choose a loader (More loaders can be added with plugins)",
		loaders,
		allow_inherit,
	)
}

fn prompt_optional<T: Display + Clone>(
	message: &str,
	values: impl IntoIterator<Item = T>,
	allow_inherit: bool,
) -> anyhow::Result<Option<T>> {
	let mut options = Vec::new();
	if allow_inherit {
		options.push(OptionalPrompt::Inherit);
	}
	options.extend(values.into_iter().map(OptionalPrompt::Value));

	match Select::new(message, options)
		.prompt()
		.context("Prompt failed")?
	{
		OptionalPrompt::Inherit => Ok(None),
		OptionalPrompt::Value(value) => Ok(Some(value)),
	}
}

#[derive(Clone)]
enum OptionalPrompt<T> {
	Inherit,
	Value(T),
}

impl<T: Display> Display for OptionalPrompt<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Inherit => f.write_str("Inherit/Empty"),
			Self::Value(value) => value.fmt(f),
		}
	}
}

/// Pick an ID for a new instance
pub fn pick_instance_id() -> anyhow::Result<InstanceID> {
	Ok(pick_id("Type an ID for the instance")?.into())
}

/// Pick an ID for a new template
pub fn pick_template_id() -> anyhow::Result<TemplateID> {
	Ok(pick_id("Type an ID for the template")?.into())
}

fn pick_id(message: &str) -> anyhow::Result<String> {
	Ok(Text::new(message).with_validator(IDValidator).prompt()?)
}

#[derive(Clone)]
struct IDValidator;

impl StringValidator for IDValidator {
	fn validate(&self, input: &str) -> Result<Validation, inquire::CustomUserError> {
		if is_valid_instance_id(input) {
			Ok(Validation::Valid)
		} else {
			Ok(Validation::Invalid(ErrorMessage::Custom(
				"IDs must be lowercase and cannot contain special characters other than - or _"
					.into(),
			)))
		}
	}
}

/// Gets a key
pub fn get_key() -> anyhow::Result<Option<KeyEvent>> {
	if !event::poll(Duration::from_millis(10)).context("Event poll failed")? {
		return Ok(None);
	}

	let event = event::read()
		.context("event read failed")?
		.as_key_press_event();
	let Some(event) = event else {
		return Ok(None);
	};

	Ok(Some(event))
}
