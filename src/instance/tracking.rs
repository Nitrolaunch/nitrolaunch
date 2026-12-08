use std::{
	hash::{DefaultHasher, Hash, Hasher},
	path::PathBuf,
};

use anyhow::Context;
use nitro_core::io::{json_from_file, json_to_file_pretty};
use nitro_plugin::hook::hooks::{GetInstanceStatus, GetInstanceStatusArg};
use nitro_shared::{output::NitroOutput, util::utc_timestamp};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use sysinfo::{Pid, RefreshKind, System};

use crate::{io::paths::Paths, plugin::PluginManager};

/// The interval at which remote instance statuses should be updated
pub const REMOTE_STATUS_UPDATE_INTERVAL: Duration = Duration::from_millis(1500);

/// A registry of running instances
pub struct RunningInstanceRegistry {
	data: RunningInstanceRegistryDeser,
	/// Whether the contents have changed and we need to write
	is_dirty: bool,
	system: System,
	path: PathBuf,
	internal_dir: PathBuf,
}

impl RunningInstanceRegistry {
	fn get_path(paths: &Paths) -> PathBuf {
		paths.internal.join("running_instances.json")
	}

	/// Open the registry. This will hold the registry file descriptor until dropped.
	pub fn open(paths: &Paths) -> anyhow::Result<Self> {
		let path = Self::get_path(paths);
		let data = if path.exists() {
			json_from_file(&path).context("Failed to open registry file")?
		} else {
			RunningInstanceRegistryDeser::default()
		};

		let system = System::new_with_specifics(RefreshKind::nothing());

		let mut out = Self {
			data,
			is_dirty: false,
			system,
			path,
			internal_dir: paths.internal.clone(),
		};

		// Remove any dead instances so we start with a good state
		out.remove_dead_instances();

		Ok(out)
	}

	/// Re-reads the registry
	pub fn reread(&mut self) -> anyhow::Result<()> {
		let data = json_from_file(&self.path).context("Failed to read registry file")?;
		self.data = data;

		Ok(())
	}

	/// Writes data from the in-memory registry to the file
	pub fn write(&mut self) -> anyhow::Result<()> {
		if !self.is_dirty {
			return Ok(());
		}

		json_to_file_pretty(&self.path, &self.data).context("Failed to write to registry file")?;

		self.is_dirty = false;

		Ok(())
	}

	/// Updates running instances from status results from plugins
	pub async fn update_from_plugins(
		&mut self,
		fetch_remote: bool,
		plugins: &PluginManager,
		paths: &Paths,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let arg = GetInstanceStatusArg {
			remote: fetch_remote,
		};
		let results = plugins.call_hook(GetInstanceStatus, &arg, paths, o).await?;
		let statuses = results.flatten_all_results(o).await?;

		for status in &statuses {
			let exists = self.data.instances.iter().any(|x| {
				x.instance_id == status.id && x.pid == status.pid && x.is_remote == status.is_remote
			});
			if !exists {
				self.data.instances.push(RunningInstanceEntry {
					instance_id: status.id.clone(),
					pid: status.pid,
					parent_pid: status.parent_pid,
					is_remote: status.is_remote,
					is_java: status.is_java,
					account: status.account.clone(),
					launch_time: None,
					stdin_file: None,
					stdout_file: None,
				});
				self.is_dirty = true;
			}
		}

		// Remote instances that are not returned as statuses are considered dead
		if fetch_remote {
			let original_length = self.data.instances.len();
			self.data.instances.retain(|x| {
				if x.is_remote {
					let exists = statuses.iter().any(|status| {
						status.id == x.instance_id
							&& status.pid == x.pid
							&& status.is_remote == x.is_remote
					});
					if !exists {
						return false;
					}
				}
				true
			});
			if original_length != self.data.instances.len() {
				self.is_dirty = true;
			}
		}

		self.remove_dead_instances();

		Ok(())
	}

	/// Gets whether the registry is dirty (has changes that need to be written)
	pub fn is_dirty(&self) -> bool {
		self.is_dirty
	}

	/// Gets a hash of the current list of instances
	pub fn get_entries_hash(&mut self) -> u64 {
		let mut hasher = DefaultHasher::new();
		self.data.instances.hash(&mut hasher);
		hasher.finish()
	}

	/// Removes instances that aren't alive from the registry
	pub fn remove_dead_instances(&mut self) {
		let procs_to_update: Vec<_> = self
			.data
			.instances
			.iter()
			.map(|x| Pid::from_u32(x.pid))
			.collect();
		self.system
			.refresh_processes(sysinfo::ProcessesToUpdate::Some(&procs_to_update), true);

		let original_lenth = self.data.instances.len();
		self.data.instances.retain(|x| {
			// Remove old stdio files
			let is_alive = x.is_remote || is_process_alive(x.pid, &self.system, x.is_java);
			if !is_alive {
				x.remove_stdio_files(&self.internal_dir);
			}

			is_alive
		});

		if original_lenth != self.data.instances.len() {
			self.is_dirty = true;
		}
	}

	/// Adds an instance to the registry
	pub fn add_instance(&mut self, entry: RunningInstanceEntry) {
		self.data.instances.push(entry);
		self.is_dirty = true;
	}

	/// Gets an instance in the registry
	pub fn get_instance<'this>(
		&'this self,
		instance: &str,
		account: Option<&str>,
	) -> Option<&'this RunningInstanceEntry> {
		self.data.instances.iter().find(|x| {
			if let Some(account) = account
				&& x.account.as_ref().is_none_or(|x| x != account)
			{
				return false;
			}

			x.instance_id == instance
		})
	}

	/// Removes an instance from the registry
	pub fn remove_instance(&mut self, pid: u32, instance: &str, account: Option<&str>) {
		let index = self.data.instances.iter().position(|x| {
			if let Some(account) = account
				&& x.account.as_ref().is_none_or(|x| x != account)
			{
				return false;
			}

			x.pid == pid && x.instance_id == instance
		});

		if let Some(index) = index {
			self.data.instances[index].remove_stdio_files(&self.internal_dir);
			self.data.instances.remove(index);
		}

		self.is_dirty = true;
	}

	/// Kills an instance in the registry
	pub fn kill_instance(&mut self, instance: &str, account: Option<&str>) {
		let mut pids = Vec::new();
		for entry in &self.data.instances {
			if entry.is_remote {
				continue;
			}
			if let Some(account) = account
				&& entry.account.as_ref().is_none_or(|x| x != account)
			{
				continue;
			}

			if entry.instance_id == instance {
				pids.push(entry.pid);
			}
		}

		for pid in pids {
			let pid2 = Pid::from_u32(pid);
			let process = self.system.process(pid2);
			if let Some(process) = process {
				process.kill();
			}

			self.remove_instance(pid, instance, account);
		}
	}

	/// Tries to check if an instance is alive
	pub fn is_instance_alive(&self, entry: &RunningInstanceEntry) -> bool {
		entry.is_remote || is_process_alive(entry.pid, &self.system, entry.is_java)
	}

	/// Iterates over the entries in the registry
	pub fn iter_entries(&self) -> impl Iterator<Item = &RunningInstanceEntry> {
		self.data.instances.iter()
	}
}

impl Drop for RunningInstanceRegistry {
	fn drop(&mut self) {
		let _ = self.write();
	}
}

#[derive(Deserialize, Serialize, Default, Debug)]
struct RunningInstanceRegistryDeser {
	instances: Vec<RunningInstanceEntry>,
}

/// An entry for a running instance in the registry
#[derive(Serialize, Deserialize, Debug, Clone, Hash)]
pub struct RunningInstanceEntry {
	/// The ID of the instance process
	pub pid: u32,
	/// The ID of this instance
	pub instance_id: String,
	/// The PID of the process that launched this instance
	pub parent_pid: u32,
	/// Whether this is a Java instance
	#[serde(default = "default_is_java")]
	pub is_java: bool,
	/// The stdin pipe file name for this launch
	#[serde(default)]
	pub stdin_file: Option<String>,
	/// The stdout pipe file name for this launch
	#[serde(default)]
	pub stdout_file: Option<String>,
	/// The account that launched this instance
	#[serde(default)]
	#[serde(alias = "user")]
	pub account: Option<String>,
	/// The time this instance was launched, UTC timestamp in seconds
	#[serde(default)]
	pub launch_time: Option<u64>,
	/// Whether this instance is running remotely. pid and parent_pid may not be valid locally.
	#[serde(default)]
	pub is_remote: bool,
}

impl RunningInstanceEntry {
	/// Gets the runtime of this instance, if it has a launch time
	pub fn runtime(&self) -> Option<Duration> {
		self.launch_time.and_then(|x| {
			let now = utc_timestamp().ok()?;
			if now < x {
				return None;
			}
			Some(Duration::from_secs(now - x))
		})
	}

	fn remove_stdio_files(&self, internal_dir: &PathBuf) {
		let stdio_dir = internal_dir.join("stdio");
		if let Some(stdin_file) = &self.stdin_file {
			let _ = std::fs::remove_file(stdio_dir.join(stdin_file));
		}
		if let Some(stdout_file) = &self.stdout_file {
			let _ = std::fs::remove_file(stdio_dir.join(stdout_file));
		}
	}
}

fn default_is_java() -> bool {
	true
}

/// Checks if an instance process is alive
pub fn is_process_alive(pid: u32, system: &System, is_java: bool) -> bool {
	let pid = Pid::from_u32(pid);

	let process = system.process(pid);
	// The process doesn't exist
	let Some(process) = process else {
		return false;
	};

	// If there is no Java, and it should be, it probably isn't our process
	if is_java
		&& !process.name().to_string_lossy().contains("java")
		&& !process
			.cmd()
			.iter()
			.any(|x| x.to_string_lossy().contains("java"))
	{
		return false;
	}

	true
}
