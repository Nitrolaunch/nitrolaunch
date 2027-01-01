use crate::{
	commands::{call_plugin_subcommand, config::edit_temp_file, instance::prompt_instance_config},
	output::{HYPHEN_POINT, icon},
	prompt::{pick_template, pick_template_id},
};
use std::ops::DerefMut;

use super::CmdData;

use anyhow::{Context, bail};
use clap::Subcommand;
use color_print::{cprint, cprintln};
use inquire::Confirm;
use itertools::Itertools;
use nitrolaunch::{
	config::modifications::{ConfigModification, apply_modifications_and_write},
	config_crate::template::{BASE_TEMPLATE_ID, TemplateConfig, TemplateLoaderConfiguration},
	core::util::versions::MinecraftVersion,
	plugin_crate::hook::hooks::{DeleteTemplate, SaveTemplateConfigArg},
	shared::{
		NitroIcon, Side,
		output::{MessageContents, NitroOutput},
	},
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
