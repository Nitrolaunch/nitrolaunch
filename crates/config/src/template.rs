use std::collections::HashMap;

use anyhow::Context;
use nitro_shared::Side;
use nitro_shared::id::TemplateID;
use nitro_shared::loaders::Loader;
use nitro_shared::output::{MessageContents, NitroOutput};
use nitro_shared::pkg::PkgRequest;
use nitro_shared::versions::VersionPattern;
#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::instance::parse_loader_config;
use crate::package::add_or_update_package_config;

use super::instance::InstanceConfig;
use super::package::PackageConfigDeser;

/// Reserved template ID for the implicit global defaults template
pub static BASE_TEMPLATE_ID: &str = "base";

/// Configuration for a template
#[derive(Deserialize, Serialize, Clone, Default, PartialEq, Debug)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
pub struct TemplateConfig {
	/// The configuration for the instance
	#[serde(flatten)]
	pub instance: InstanceConfig,
	/// Loader configuration
	#[serde(default)]
	pub loader: TemplateLoaderConfiguration,
	/// Package configuration
	#[serde(default)]
	pub packages: TemplatePackageConfiguration,
}

impl TemplateConfig {
	/// Create a template config from an instance config
	pub fn from_instance(mut instance: InstanceConfig) -> Self {
		let loader = instance.loader.take();
		let packages = std::mem::take(&mut instance.packages);
		Self {
			instance,
			loader: TemplateLoaderConfiguration::Simple(loader),
			packages: TemplatePackageConfiguration::Simple(packages),
			..Default::default()
		}
	}

	/// Merge this template with another one
	pub fn merge(&mut self, other: Self) {
		self.instance.merge(other.instance);
		self.loader.merge(&other.loader);
		self.packages.merge(other.packages);
	}

	/// Gets the client loader of this config
	pub fn client_loader(&self) -> Option<(Loader, VersionPattern)> {
		self.client_loader_raw().map(parse_loader_config)
	}

	/// Gets the client loader of this config as a versioned string
	pub fn client_loader_raw(&self) -> Option<&str> {
		self.loader
			.client_raw()
			.map(|x| x.as_str())
			.or(self.instance.loader.as_deref())
	}

	/// Gets the server loader of this config
	pub fn server_loader(&self) -> Option<(Loader, VersionPattern)> {
		self.server_loader_raw().map(parse_loader_config)
	}

	/// Gets the server loader of this config as a versioned string
	pub fn server_loader_raw(&self) -> Option<&str> {
		self.loader
			.server_raw()
			.map(|x| x.as_str())
			.or(self.instance.loader.as_deref())
	}
}

/// Different representations of loader configuration on a template
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(untagged)]
pub enum TemplateLoaderConfiguration {
	/// Same loader for client and server
	Simple(Option<String>),
	/// Full configuration
	Full {
		/// Loader for the client
		client: Option<String>,
		/// Loader for the server
		server: Option<String>,
	},
}

impl Default for TemplateLoaderConfiguration {
	fn default() -> Self {
		Self::Simple(None)
	}
}

impl TemplateLoaderConfiguration {
	/// Gets the client side of this configuration
	pub fn client(&self) -> Option<(Loader, VersionPattern)> {
		self.client_raw().map(|x| parse_loader_config(x))
	}

	/// Gets the client side of this configuration as a versioned string
	pub fn client_raw(&self) -> Option<&String> {
		match self {
			Self::Simple(loader) => loader.as_ref(),
			Self::Full { client, .. } => client.as_ref(),
		}
	}

	/// Gets the server side of this configuration
	pub fn server(&self) -> Option<(Loader, VersionPattern)> {
		self.server_raw().map(|x| parse_loader_config(x))
	}

	/// Gets the server side of this configuration as a versioned string
	pub fn server_raw(&self) -> Option<&String> {
		match self {
			Self::Simple(loader) => loader.as_ref(),
			Self::Full { server, .. } => server.as_ref(),
		}
	}

	/// Merges this configuration with another one
	pub fn merge(&mut self, other: &Self) {
		let out = Self::Full {
			client: other.client_raw().or(self.client_raw()).cloned(),
			server: other.server_raw().or(self.server_raw()).cloned(),
		};
		*self = if out.client_raw() == out.server_raw() {
			Self::Simple(out.client_raw().cloned())
		} else {
			out
		};
	}
}

/// Different representations of package configuration on a template
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(untagged)]
pub enum TemplatePackageConfiguration {
	/// Is just a list of packages for every instance
	Simple(Vec<PackageConfigDeser>),
	/// Full configuration
	Full {
		/// Packages to apply to every instance
		#[serde(default)]
		global: Vec<PackageConfigDeser>,
		/// Packages to apply to only clients
		#[serde(default)]
		client: Vec<PackageConfigDeser>,
		/// Packages to apply to only servers
		#[serde(default)]
		server: Vec<PackageConfigDeser>,
	},
}

impl Default for TemplatePackageConfiguration {
	fn default() -> Self {
		Self::Simple(Vec::new())
	}
}

impl TemplatePackageConfiguration {
	/// Merge this configuration with one from another template, with right taking precedence
	pub fn merge(&mut self, other: Self) {
		match (&mut *self, other) {
			(Self::Simple(left), Self::Simple(right)) => {
				left.extend(right);
			}
			(Self::Full { global, .. }, Self::Simple(right)) => {
				global.extend(right);
			}
			(
				Self::Simple(left),
				Self::Full {
					global,
					client,
					server,
				},
			) => {
				left.extend(global);
				*self = Self::Full {
					global: left.clone(),
					client,
					server,
				};
			}
			(
				Self::Full {
					global: global1,
					client: client1,
					server: server1,
				},
				Self::Full {
					global: global2,
					client: client2,
					server: server2,
				},
			) => {
				global1.extend(global2);
				client1.extend(client2);
				server1.extend(server2);
			}
		}
	}

	/// Validate all the configured packages
	pub fn validate(&self) -> anyhow::Result<()> {
		match &self {
			Self::Simple(global) => {
				for pkg in global {
					pkg.validate()?;
				}
			}
			Self::Full {
				global,
				client,
				server,
			} => {
				for pkg in global.iter().chain(client.iter()).chain(server.iter()) {
					pkg.validate()?;
				}
			}
		}

		Ok(())
	}

	/// Iterate over all of the packages
	pub fn iter<'a>(&'a self) -> Box<dyn Iterator<Item = &'a PackageConfigDeser> + 'a> {
		match &self {
			Self::Simple(global) => Box::new(global.iter()),
			Self::Full {
				global,
				client,
				server,
			} => Box::new(global.iter().chain(client.iter()).chain(server.iter())),
		}
	}

	/// Iterate over the global package list
	pub fn iter_global(&self) -> impl Iterator<Item = &PackageConfigDeser> {
		match &self {
			Self::Simple(global) => global,
			Self::Full { global, .. } => global,
		}
		.iter()
	}

	/// Iterate over the package list for a specific side
	pub fn iter_side(&self, side: Side) -> impl Iterator<Item = &PackageConfigDeser> {
		match &self {
			Self::Simple(..) => [].iter(),
			Self::Full { client, server, .. } => match side {
				Side::Client => client.iter(),
				Side::Server => server.iter(),
			},
		}
	}

	/// Adds a package to the configuration
	pub fn add_package(&mut self, pkg: PackageConfigDeser, side: Option<Side>) {
		match side {
			Some(Side::Client) => match self {
				Self::Simple(global) => {
					*self = Self::Full {
						global: global.clone(),
						client: vec![pkg],
						server: Vec::new(),
					}
				}
				Self::Full { client, .. } => add_or_update_package_config(client, pkg),
			},
			Some(Side::Server) => match self {
				Self::Simple(global) => {
					*self = Self::Full {
						global: global.clone(),
						client: Vec::new(),
						server: vec![pkg],
					}
				}
				Self::Full { server, .. } => add_or_update_package_config(server, pkg),
			},
			None => match self {
				Self::Simple(global) => add_or_update_package_config(global, pkg),
				Self::Full { global, .. } => add_or_update_package_config(global, pkg),
			},
		}
	}

	/// Removes a package from the configuration
	pub fn remove_package(&mut self, req: &PkgRequest) {
		match self {
			Self::Simple(global) => {
				global.retain(|pkg| pkg.get_req() != *req);
			}
			Self::Full {
				global,
				client,
				server,
			} => {
				client.retain(|pkg| pkg.get_req() != *req);
				server.retain(|pkg| pkg.get_req() != *req);
				global.retain(|pkg| pkg.get_req() != *req);
			}
		}
	}

	/// Removes a package from the configuration, only on the specified side
	pub fn remove_package_from_side(&mut self, req: &PkgRequest, side: Option<Side>) {
		match self {
			Self::Simple(global) => {
				global.retain(|pkg| pkg.get_req() != *req);
			}
			Self::Full {
				global,
				client,
				server,
			} => match side {
				Some(Side::Client) => {
					client.retain(|pkg| pkg.get_req() != *req);
				}
				Some(Side::Server) => {
					server.retain(|pkg| pkg.get_req() != *req);
				}
				None => {
					global.retain(|pkg| pkg.get_req() != *req);
				}
			},
		}
	}
}

/// Consolidates template configs into the full templates
pub fn consolidate_template_configs(
	templates: HashMap<TemplateID, &TemplateConfig>,
	o: &mut impl NitroOutput,
) -> HashMap<TemplateID, TemplateConfig> {
	let mut out: HashMap<_, TemplateConfig> = HashMap::with_capacity(templates.len());

	let max_iterations = 10000;

	// We do this by repeatedly finding a template with an already resolved ancenstor
	let mut i = 0;
	while out.len() != templates.len() {
		for (id, template) in &templates {
			// Don't redo templates that are already done
			if out.contains_key(id) {
				continue;
			}

			if template.instance.from.is_empty() {
				// Templates with no ancestor can just be added directly to the output, after deriving from the base template
				let mut template = (*template).clone();
				if let Some(base_template) =
					templates.get(&TemplateID::from(BASE_TEMPLATE_ID.to_string()))
					&& !template.instance.is_remote
					&& **id != *BASE_TEMPLATE_ID
				{
					let overlay = template;
					template = (*base_template).clone();
					template.merge(overlay);
				}
				out.insert(id.clone(), template);
			} else {
				for parent in template.instance.from.iter() {
					// If the parent is already in the map (already consolidated) then we can derive from it and add to the map
					let parent_id = TemplateID::from(parent.clone());
					if let Some(parent) = out.get(&parent_id) {
						let mut new = parent.clone();
						new.merge((*template).clone());
						out.insert(id.clone(), new);
					} else {
						// Check if the parent template actually doesn't exist or if we just haven't consolidated it yet
						if !templates.contains_key(&parent_id) {
							o.display(MessageContents::Error(format!(
								"Parent template '{parent}' does not exist"
							)));
						}
					}
				}
			}
		}

		i += 1;
		if i > max_iterations {
			panic!(
				"Max iterations exceeded while resolving templates. You likely have cyclic templates."
			);
		}
	}

	out
}

impl InstanceConfig {
	/// Applies the derived templates of this config
	pub fn apply_templates(
		&mut self,
		templates: &HashMap<TemplateID, &TemplateConfig>,
	) -> anyhow::Result<Self> {
		let inherited_templates: anyhow::Result<Vec<_>> = self
			.from
			.iter()
			.map(|x| {
				templates
					.get(&TemplateID::from(x.clone()))
					.map(|x| *x)
					.with_context(|| format!("Derived template '{x}' does not exist"))
			})
			.collect();
		let mut inherited_templates = inherited_templates?;
		if let Some(base_template) = templates.get(&TemplateID::from(BASE_TEMPLATE_ID.to_string()))
		{
			inherited_templates.insert(0, *base_template);
		}

		// Merge with the template
		let mut config = self.clone();
		for template in &inherited_templates {
			let mut template_config = template.instance.clone();
			template_config.merge(config);
			config = template_config;
		}

		let side = config.side.context("Instance type was not specified")?;

		// Consolidate all of the package configs into the instance package config list
		let packages = consolidate_package_configs(&inherited_templates, &config, side);

		config.packages = packages.clone();

		// Loader
		let template_loaders = inherited_templates.iter().fold(
			TemplateLoaderConfiguration::default(),
			|mut acc, template| {
				acc.merge(&template.loader);
				acc
			},
		);

		let loader = match side {
			Side::Client => config
				.loader
				.clone()
				.or(template_loaders.client_raw().cloned()),
			Side::Server => config
				.loader
				.clone()
				.or(template_loaders.server_raw().cloned()),
		};

		config.loader = loader.clone();

		Ok(config)
	}
}

/// Combines all of the package configs from global, template, and instance together into
/// the configurations for just one instance
pub fn consolidate_package_configs(
	templates: &[&TemplateConfig],
	instance: &InstanceConfig,
	side: Side,
) -> Vec<PackageConfigDeser> {
	// We use a map so that we can override packages from more general sources
	// with those from more specific ones
	let mut map = HashMap::new();
	for template in templates {
		for pkg in template.packages.iter_global() {
			map.insert(pkg.get_req(), pkg.clone());
		}
		for pkg in template.packages.iter_side(side) {
			map.insert(pkg.get_req(), pkg.clone());
		}
	}
	for pkg in &instance.packages {
		map.insert(pkg.get_req(), pkg.clone());
	}

	map.into_values().collect()
}

#[cfg(test)]
mod tests {
	use nitro_shared::{output::NoOp, util::DeserListOrSingle};

	use super::*;

	/// Make sure that consolidated templates are not removed
	#[test]
	fn test_consolidated_still_exists() {
		let template1 = TemplateConfig::default();
		let template2 = TemplateConfig {
			instance: InstanceConfig {
				from: DeserListOrSingle::Single("foo".into()),
				..Default::default()
			},
			..Default::default()
		};
		let mut templates = HashMap::new();
		templates.insert(TemplateID::from("foo"), &template1);
		templates.insert(TemplateID::from("bar"), &template2);

		// Ensure determinism
		for _ in 0..30 {
			let consolidated = consolidate_template_configs(templates.clone(), &mut NoOp);
			assert!(consolidated.contains_key(&TemplateID::from("foo")));
			assert!(consolidated.contains_key(&TemplateID::from("bar")));
		}
	}
}
