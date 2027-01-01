use crate::{
	commands::{call_plugin_subcommand, config::edit_temp_file, instance::prompt_instance_config},
	output::{HYPHEN_POINT, icon},
	prompt::{pick_instance, pick_template, pick_template_id},
};
use std::ops::DerefMut;

use super::CmdData;

use anyhow::{Context, bail};
use clap::Subcommand;
use color_print::{cprint, cprintln};
use inquire::Confirm;
use itertools::Itertools;
use nitrolaunch::{
	config::{
		Config,
		modifications::{ConfigModification, apply_modifications_and_write},
	},
	config_crate::template::{BASE_TEMPLATE_ID, TemplateConfig, TemplateLoaderConfiguration},
	core::util::versions::MinecraftVersion,
	instance_crate::template::{ComponentMergeMode, TemplateComponent},
	plugin_crate::hook::hooks::{DeleteTemplate, SaveTemplateConfigArg},
	shared::{
		NitroIcon, Side,
		id::{InstanceID, TemplateID},
		output::{MessageContents, NitroOutput},
	},
	template::{get_format, load_formats},
};

pub mod browse;

#[derive(Debug, Subcommand)]
pub enum TemplateSubcommand {
	#[command(about = "List all templates")]
	#[clap(alias = "ls")]
	List {
		/// Whether to remove formatting and warnings from the output
		#[arg(short, long)]
		raw: bool,
	},
	#[command(about = "Print useful information about a template")]
	Info { template: Option<String> },
	#[command(about = "Easily create a new template")]
	Add {
		/// A plugin to create this template with. Not all plugins support creating templates.
		#[arg(short, long)]
		plugin: Option<String>,
	},
	#[command(about = "Browse the components in a template")]
	Browse { template: Option<String> },
	#[command(about = "Edit configuration for a template")]
	Edit {
		/// The template to edit
		template: Option<String>,
	},
	#[command(about = "Delete a template forever")]
	Delete {
		/// The template to delete
		template: Option<String>,
	},
	#[command(about = "Edit the base template configuration")]
	EditBase,
	#[command(about = "Duplicates a template into a new one")]
	Duplicate {
		/// The template to duplicate
		template: Option<String>,
		/// The ID of the new template
		new_id: Option<String>,
	},
	#[command(about = "Unlink a template from its parents and combine into a single config")]
	Consolidate { template: Option<String> },
	#[clap(external_subcommand)]
	External(Vec<String>),
}

pub async fn run(subcommand: TemplateSubcommand, data: &mut CmdData<'_>) -> anyhow::Result<()> {
	match subcommand {
		TemplateSubcommand::Add { plugin } => add(data, plugin).await,
		TemplateSubcommand::List { raw } => list(data, raw).await,
		TemplateSubcommand::Info { template } => info(data, template).await,
		TemplateSubcommand::Browse { template } => browse::run_template(data, template).await,
		TemplateSubcommand::Delete { template } => delete(data, template).await,
		TemplateSubcommand::Edit { template } => edit(data, template).await,
		TemplateSubcommand::EditBase => edit(data, Some(BASE_TEMPLATE_ID.to_string())).await,
		TemplateSubcommand::Duplicate { template, new_id } => {
			duplicate(data, template, new_id).await
		}
		TemplateSubcommand::Consolidate { template } => consolidate(data, template).await,
		TemplateSubcommand::External(args) => {
			call_plugin_subcommand(args, Some("template"), data).await
		}
	}
}

async fn add(data: &mut CmdData<'_>, plugin: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let mut raw_config = data.get_raw_config()?;
	let id = pick_template_id()?;
	let instance_config = prompt_instance_config(data, plugin, true).await?;

	apply_modifications_and_write(
		&mut raw_config,
		vec![ConfigModification::AddTemplate(
			id,
			TemplateConfig::from_instance(instance_config),
		)],
		&data.paths,
		&data.config.get().plugins,
		data.output,
	)
	.await
	.context("Failed to write modified config")?;

	data.output
		.display(MessageContents::Success("Template added".into()));

	Ok(())
}

async fn list(data: &mut CmdData<'_>, raw: bool) -> anyhow::Result<()> {
	data.ensure_config(!raw).await?;
	let config = data.config.get_mut();

	for (id, _) in config.templates.iter().sorted_by_key(|x| x.0) {
		if raw {
			println!("{id}");
		} else {
			cprintln!("{}<b>{}", HYPHEN_POINT, id);
		}
	}

	Ok(())
}

async fn info(data: &mut CmdData<'_>, id: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get_mut();

	let id = pick_template(id, config)?;

	fn print_indent() {
		print!("   ");
	}

	let template = config
		.templates
		.get(&id)
		.with_context(|| format!("Unknown template '{id}'"))?;

	cprintln!("{} <s><g>Template <b>{}", icon(NitroIcon::Box), id);
	if let Some(version) = &template.config().instance.version {
		print_indent();
		cprintln!(
			"{} <s>Version:</s> <g>{}",
			icon(NitroIcon::Tag),
			MinecraftVersion::from_deser(version)
		);
	}

	if let Some(side) = template.config().instance.side {
		print_indent();
		cprint!("{}Type: ", HYPHEN_POINT);
		match side {
			Side::Client => cprintln!("<y!>Client"),
			Side::Server => cprintln!("<c!>Server"),
		}
	}

	print_indent();
	match &template.config().loader {
		TemplateLoaderConfiguration::Simple(Some(loader)) => {
			cprintln!("{} <s>Loader:</s> <g>{loader}", icon(NitroIcon::BoxDot));
		}
		TemplateLoaderConfiguration::Full { client, server } => {
			if let Some(loader) = client {
				cprintln!("<s>Client Loader:</s> <g>{loader}");
			}
			if let Some(loader) = server {
				cprintln!("<s>Server Loader:</s> <g>{loader}");
			}
		}
		_ => {}
	}

	print_indent();
	cprintln!("{} <s>Packages:", icon(NitroIcon::Box));
	cprintln!("   <s>Global Packages:");
	for pkg in template.config().packages.iter_global() {
		print_indent();
		cprint!("{}", HYPHEN_POINT);
		cprint!("<b!>{}<g!>", pkg.get_id());
		cprintln!();
	}
	cprintln!("   <s>Client Packages:");
	for pkg in template.config().packages.iter_side(Side::Client) {
		print_indent();
		cprint!("{}", HYPHEN_POINT);
		cprint!("<b!>{}<g!>", pkg.get_id());
		cprintln!();
	}
	cprintln!("   <s>Server Packages:");
	for pkg in template.config().packages.iter_side(Side::Server) {
		print_indent();
		cprint!("{}", HYPHEN_POINT);
		cprint!("<b!>{}<g!>", pkg.get_id());
		cprintln!();
	}

	Ok(())
}

async fn delete(data: &mut CmdData<'_>, id: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let mut raw_config = data.get_raw_config()?;
	let config = data.config.get_mut();

	let id = pick_template(id, config)?;
	if id.to_string() == BASE_TEMPLATE_ID {
		bail!("The base template cannot be deleted");
	}

	let template = config
		.templates
		.get(&id)
		.with_context(|| format!("Unknown template '{id}'"))?;

	let prompt = Confirm::new("Are you SURE you want to delete this template? (y/n)");
	if !prompt.prompt()? {
		cprintln!("<r>Cancelled.");
		return Ok(());
	}

	let mut process = data.output.get_process();
	process.display(MessageContents::StartProcess("Deleting template".into()));

	if let Some(source_plugin) = &template.config().instance.source_plugin {
		if !template.config().instance.is_deletable {
			bail!("Plugin template does not support deletion");
		}

		let arg = SaveTemplateConfigArg {
			id: id.to_string(),
			config: template.original_config().clone(),
		};

		let result = config
			.plugins
			.call_hook_on_plugin(
				DeleteTemplate,
				source_plugin,
				&arg,
				&data.paths,
				process.deref_mut(),
			)
			.await?;
		if let Some(result) = result {
			result.result(process.deref_mut()).await?;
		}
	} else {
		let modifications = vec![ConfigModification::RemoveTemplate(id)];
		apply_modifications_and_write(
			&mut raw_config,
			modifications,
			&data.paths,
			&config.plugins,
			process.deref_mut(),
		)
		.await
		.context("Failed to modify and write config")?;
	}

	process.display(MessageContents::Success("Template deleted".into()));

	Ok(())
}

async fn edit(data: &mut CmdData<'_>, id: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let mut raw_config = data.get_raw_config()?;
	let config = data.config.get_mut();

	let id = pick_template(id, config)?;

	let template = config
		.templates
		.get_mut(&id)
		.with_context(|| format!("Unknown template '{id}'"))?;

	let mut temp_config = template.original_config().clone();
	if temp_config.instance.source_plugin.is_some() && !temp_config.instance.is_editable {
		bail!("This plugin template does not support editing");
	}
	temp_config.instance.remove_plugin_only_fields();

	let text = serde_json::to_string_pretty(&temp_config).context("Failed to serialize config")?;
	let edited = edit_temp_file(&text, &format!("Editing template {id}"), &data.paths)?;
	let mut new_config: TemplateConfig = serde_json::from_str(&edited)
		.context("Failed to serialize. Make sure your config is valid JSON")?;
	new_config
		.instance
		.restore_plugin_only_fields(&template.original_config().instance);

	let modifications = vec![ConfigModification::UpdateTemplate(id, new_config)];
	apply_modifications_and_write(
		&mut raw_config,
		modifications,
		&data.paths,
		&config.plugins,
		data.output,
	)
	.await
	.context("Failed to modify and write config")?;

	data.output
		.display(MessageContents::Success("Changes saved".into()));

	Ok(())
}

async fn duplicate(
	data: &mut CmdData<'_>,
	template: Option<String>,
	new_id: Option<String>,
) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get();

	let template = pick_template(template, config)?;

	let new_id = if let Some(new_id) = new_id {
		new_id.into()
	} else {
		pick_template_id()?
	};

	config
		.duplicate_template(
			&template,
			&new_id,
			&data.paths,
			&config.plugins,
			data.output,
		)
		.await?;

	data.output
		.display(MessageContents::Success("Changes saved".into()));

	Ok(())
}

async fn consolidate(data: &mut CmdData<'_>, template: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get();

	let template = pick_template(template, config)?;

	config
		.consolidate_template(&template, &data.paths, &config.plugins, data.output)
		.await?;

	data.output
		.display(MessageContents::Success("Changes saved".into()));

	Ok(())
}

pub async fn include(data: &mut CmdData<'_>, args: Vec<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get_mut();

	let args = IncludeArgs::parse(args, config)?;

	let instance = config
		.instances
		.get(&args.instance)
		.context("Instance does not exist")?;
	let template = config
		.templates
		.get_mut(&args.template)
		.context("Template does not exist")?;

	let Some(instance_dir) = instance.dir() else {
		bail!("Instance does not have a local directory");
	};

	data.output.start_process();
	data.output.display(MessageContents::StartProcess(format!(
		"Including components from template {} into instance {}",
		args.template, args.instance
	)));

	let formats = load_formats(&data.paths, &config.plugins, data.output)
		.await
		.context("Failed to load component formats")?;

	for (format, path) in args.paths {
		let format = get_format(&format, &formats)
			.with_context(|| format!("Unknown component format: {format}"))?;
		if let Some(merge_mode) = args.merge_mode {
			if !format.merge_modes.contains_key(&merge_mode) {
				bail!(
					"Format {} does not support merge mode {:?}",
					format.id,
					merge_mode
				);
			}
		}

		let component = TemplateComponent {
			path: path.clone(),
			format: format.id.clone(),
			plugin: format.plugin.clone(),
			name: None,
			hash: String::new(),
			merge_mode: args.merge_mode,
			side: None,
		};

		template
			.include(
				&component,
				&format,
				instance_dir,
				instance.config(),
				&data.paths,
				&config.plugins,
				data.output,
			)
			.await
			.with_context(|| format!("Failed to include component {component:?}"))?;
	}

	data.output.display(MessageContents::Success(
		"Components included successfully".into(),
	));
	data.output.end_process();

	Ok(())
}

struct IncludeArgs {
	/// (format, path)
	paths: Vec<(String, String)>,
	template: TemplateID,
	instance: InstanceID,
	merge_mode: Option<ComponentMergeMode>,
}

impl IncludeArgs {
	fn parse(args: Vec<String>, config: &Config) -> anyhow::Result<Self> {
		let mut mode = ArgParserMode::Format;
		let mut paths = Vec::new();
		let mut instance = None;
		let mut template = None;
		let mut merge_mode = None;
		for arg in args {
			match mode {
				ArgParserMode::Format => match arg.as_str() {
					"in" => mode = ArgParserMode::Template,
					"from" => mode = ArgParserMode::Instance,
					"under" => merge_mode = Some(ComponentMergeMode::MergeUnder),
					"over" => merge_mode = Some(ComponentMergeMode::MergeOver),
					"replace" => merge_mode = Some(ComponentMergeMode::Replace),
					"skip" => merge_mode = Some(ComponentMergeMode::Skip),
					"append" => merge_mode = Some(ComponentMergeMode::Append),
					"prepend" => merge_mode = Some(ComponentMergeMode::Prepend),
					_ => mode = ArgParserMode::Path(arg),
				},
				ArgParserMode::Path(format) => {
					paths.push((format, arg));
					mode = ArgParserMode::Format;
				}
				ArgParserMode::Instance => {
					instance = Some(arg);
					mode = ArgParserMode::Format;
				}
				ArgParserMode::Template => {
					template = Some(arg);
					mode = ArgParserMode::Format;
				}
			}
		}

		if paths.is_empty() {
			bail!(
				"No components specified. Use the syntax: <format> <path>... in <template> from <instance>"
			);
		}

		let instance = pick_instance(instance, config)?;
		let template = pick_template(template, config)?;

		Ok(Self {
			paths,
			template,
			instance,
			merge_mode,
		})
	}
}

/// What the arg parser is looking for next
enum ArgParserMode {
	Format,
	Path(String),
	Template,
	Instance,
}
