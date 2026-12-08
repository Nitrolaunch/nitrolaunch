use nitro_core::io::files::open_file_append;
use nitro_core::launch::get_stdio_file_path;
use nitro_core::{NitroCore, QuickPlayType};
use nitro_shared::util::utc_timestamp;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;
use sysinfo::{Pid, System};

use anyhow::{Context, bail};
use nitro_config::instance::{LaunchMode, QuickPlay, WrapperCommand};
use nitro_core::account::{AccountID, AccountManager};
use nitro_core::io::java::install::JavaInstallationKind;
use nitro_plugin::hook::call::HookHandles;
use nitro_plugin::hook::hooks::{
	InstanceLaunchArg, OnInstanceLaunch, OnInstanceStop, ReplaceInstanceLaunch, WhileInstanceLaunch,
};
use nitro_shared::id::InstanceID;
use nitro_shared::java_args::MemoryNum;
use nitro_shared::output::{MessageContents, NitroOutput};
use nitro_shared::{Side, UpdateDepth, translate};
use tokio::io::{AsyncWriteExt, Stdout};

use super::tracking::RunningInstanceRegistry;
use super::update::manager::UpdateManager;
use crate::instance::tracking::{RunningInstanceEntry, is_process_alive};
use crate::instance::update::manager::UpdateSettings;
use crate::instance::update::{InstanceUpdateContext, UpdateFacets};
use crate::instance::world_files::WorldFilesWatcher;
use crate::io::paths::Paths;
use crate::plugin::PluginManager;

use super::Instance;

impl Instance {
	/// Launch the instance process
	pub async fn launch<'a, O: NitroOutput>(
		&mut self,
		settings: LaunchSettings,
		ctx: &mut InstanceUpdateContext<'a, O>,
	) -> anyhow::Result<InstanceHandle> {
		let manager = UpdateManager::from_settings(UpdateSettings {
			depth: UpdateDepth::Shallow,
			offline_auth: settings.offline_auth,
		});

		let core_version = ctx
			.core
			.get_version(&self.version, manager.settings.depth, ctx.output)
			.await?;
		let version_info = core_version.get_version_info();

		// Skip the update if we have a custom launch because the plugin is responsible for handling updates in that case
		if self.dir.is_some() && self.config.launch_mode == LaunchMode::Normal {
			self.update(UpdateDepth::Shallow, UpdateFacets::all(), ctx)
				.await
				.context("Failed to update instance")?;
		}

		let hook_arg = InstanceLaunchArg {
			id: self.id.to_string(),
			side: Some(self.side()),
			inst_dir: self.dir.as_ref().map(|x| x.to_string_lossy().into()),
			version_info: version_info.clone(),
			config: self.config.clone(),
			pid: None,
			classpath: None,
			stdout_path: None,
			stdin_path: None,
		};

		// Make sure that any fluff from the update gets ended
		ctx.output.end_process();

		ctx.output.display(MessageContents::Simple(translate!(
			ctx.output,
			PreparingLaunch
		)));
		let mut section = ctx.output.get_section();

		// Run pre-launch hooks
		let results = ctx
			.plugins
			.call_hook(OnInstanceLaunch, &hook_arg, ctx.paths, section.deref_mut())
			.await
			.context("Failed to call on launch hook")?;
		results.all_results(section.deref_mut()).await?;

		if self.dir.is_some() && self.config.launch_mode == LaunchMode::Normal {
			self.launch_standard(
				ctx.core,
				hook_arg,
				ctx.paths,
				ctx.plugins,
				settings,
				ctx.accounts,
				section.deref_mut(),
			)
			.await
		} else {
			let account = ctx
				.accounts
				.get_chosen_account()
				.map(|x| x.get_id().clone());
			self.launch_custom(
				hook_arg,
				account,
				ctx.paths,
				ctx.plugins,
				section.deref_mut(),
			)
			.await
		}
	}

	/// Standard Java launch
	async fn launch_standard(
		&mut self,
		core: &NitroCore,
		mut hook_arg: InstanceLaunchArg,
		paths: &Paths,
		plugins: &PluginManager,
		settings: LaunchSettings,
		accounts: &mut AccountManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<InstanceHandle> {
		let selected_account = accounts.get_chosen_account().map(|x| x.get_id().clone());
		let selected_account = selected_account.map(|x| x.to_string());

		let core_version = core
			.get_version(&self.version, UpdateDepth::Shallow, o)
			.await?;

		let mut instance = self
			.create_core_instance(&core_version, paths, o)
			.await
			.context("Failed to create core instance")?;

		instance.pipe_stdin(settings.pipe_stdin);

		// Launch the instance using core
		let handle = instance
			.launch_with_handle(accounts, settings.offline_auth, settings.quick_play, o)
			.await
			.context("Failed to launch core instance")?;

		hook_arg.pid = Some(handle.get_pid());
		hook_arg.classpath = Some(handle.classpath().get_str());
		hook_arg.stdout_path = Some(handle.stdout_path().to_string_lossy().to_string());
		hook_arg.stdin_path = handle.stdin_path().map(|x| x.to_string_lossy().to_string());

		// Run while_instance_launch hooks alongside
		let hook_handles = plugins
			.call_hook(WhileInstanceLaunch, &hook_arg, paths, o)
			.await
			.context("Failed to call while launch hook")?;

		let world_files = if self.side() == Side::Client {
			Some(
				WorldFilesWatcher::new(self.dir.as_ref().unwrap(), plugins.clone())
					.context("Failed to setup world files watcher")?,
			)
		} else {
			None
		};

		let handle = InstanceHandle {
			instance_id: self.id.clone(),
			hook_handles,
			hook_arg,
			stdout: tokio::io::stdout(),
			is_silent: false,
			output_fn: None,
			account: selected_account.clone(),
			inner: InstanceHandleInner::Standard {
				inner: handle,
				world_files,
			},
		};

		let _ = handle.create_tracking_entry(paths);

		Ok(handle)
	}

	/// Custom launch using a plugin
	async fn launch_custom(
		&mut self,
		mut hook_arg: InstanceLaunchArg,
		selected_account: Option<AccountID>,
		paths: &Paths,
		plugins: &PluginManager,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<InstanceHandle> {
		// Set up stdio
		let mut stdout_path = get_stdio_file_path(&paths.core, false);
		let stdin_path = get_stdio_file_path(&paths.core, true);
		hook_arg.stdout_path = Some(stdout_path.to_string_lossy().to_string());
		hook_arg.stdin_path = Some(stdin_path.to_string_lossy().to_string());

		let result = plugins
			.call_hook(ReplaceInstanceLaunch, &hook_arg, paths, o)
			.await
			.context("Failed to call custom launch hook")?;

		// If this is a background launch, we need to wait for the hook to finish now
		let (pid, handles) = if self.config.launch_mode == LaunchMode::Background {
			let Some(result) = result.first_some(o).await? else {
				bail!("No plugins handled custom launch for this instance");
			};

			hook_arg.pid = result.pid;
			// Use the result stdout path if it gives one
			stdout_path = result.stdout_path.map(PathBuf::from).unwrap_or(stdout_path);
			(result.pid, None)
		} else {
			(None, Some(result))
		};

		// Run while_instance_launch hooks alongside
		let hook_handles = plugins
			.call_hook(WhileInstanceLaunch, &hook_arg, paths, o)
			.await
			.context("Failed to call while launch hook")?;

		let stdout_file = File::open(&stdout_path).ok();
		let stdin_file = open_file_append(&stdin_path).ok();

		let selected_account = selected_account.map(|x| x.to_string());

		let handle = InstanceHandle {
			instance_id: self.id.clone(),
			hook_handles,
			hook_arg,
			stdout: tokio::io::stdout(),
			is_silent: false,
			output_fn: None,
			account: selected_account.clone(),
			inner: InstanceHandleInner::Plugin {
				pid,
				handles,
				stdout_file,
				stdin_file,
				stdout_path,
				stdin_path,
			},
		};

		let _ = handle.create_tracking_entry(paths);

		Ok(handle)
	}
}

/// Settings for launch provided to the instance launch function
pub struct LaunchSettings {
	/// Whether to do offline auth
	pub offline_auth: bool,
	/// Whether to pipe the stdin of this process into the instance process
	pub pipe_stdin: bool,
	/// Quick play for the launch
	pub quick_play: Option<QuickPlayType>,
}

/// Options for launching after conversion from the deserialized version
#[derive(Debug)]
pub struct LaunchOptions {
	/// Java kind
	pub java: JavaInstallationKind,
	/// JVM arguments
	pub jvm_args: Vec<String>,
	/// Game arguments
	pub game_args: Vec<String>,
	/// Minimum JVM memory
	pub min_mem: Option<MemoryNum>,
	/// Maximum JVM memory
	pub max_mem: Option<MemoryNum>,
	/// Environment variables
	pub env: HashMap<String, String>,
	/// Wrapper command
	pub wrapper: Option<WrapperCommand>,
	/// Quick Play options
	pub quick_play: QuickPlay,
	/// Whether or not to use the Log4J configuration
	pub use_log4j_config: bool,
}

/// A handle for an instance
pub struct InstanceHandle {
	/// The ID of the instance
	instance_id: InstanceID,
	/// Handles for hooks running while the instance is running
	hook_handles: HookHandles<WhileInstanceLaunch>,
	/// Arg to pass to the stop hook when the instance is stopped
	hook_arg: InstanceLaunchArg,
	/// Global stdout
	stdout: Stdout,
	/// Whether to redirect stdin and stdout to the process stdin and stdout
	is_silent: bool,
	/// Custom function when outputting to stdout
	output_fn: Option<Box<dyn FnMut(&[u8]) + 'static>>,
	/// The account that launched this instance
	account: Option<String>,
	/// Inner implementation
	inner: InstanceHandleInner,
}

/// Inner implementation for an InstanceHandle,
/// depending on whether this is a normal launch or a plugin launch
enum InstanceHandleInner {
	Standard {
		/// Core InstanceHandle with the process
		inner: nitro_core::InstanceHandle,
		/// Shared world file watcher
		world_files: Option<WorldFilesWatcher>,
	},
	Plugin {
		/// PID of the instance process
		pid: Option<u32>,
		/// Hook handle for the launched instance if we are in wait mode
		handles: Option<HookHandles<ReplaceInstanceLaunch>>,
		/// Stdout file for the process
		stdout_file: Option<File>,
		/// Stdin file for the process
		stdin_file: Option<File>,
		/// Stdout file path
		stdout_path: PathBuf,
		/// Stdin file path
		stdin_path: PathBuf,
	},
}

impl InstanceHandle {
	fn create_tracking_entry(&self, paths: &Paths) -> anyhow::Result<()> {
		let Some(pid) = self.get_pid() else {
			return Ok(());
		};

		let mut registry = RunningInstanceRegistry::open(paths)
			.context("Failed to open registry of running instances")?;
		let entry = RunningInstanceEntry {
			instance_id: self.instance_id.to_string(),
			pid,
			parent_pid: std::process::id(),
			is_java: matches!(&self.inner, InstanceHandleInner::Standard { .. }),
			stdin_file: self
				.stdin()
				.map(|x| x.file_name().unwrap().to_string_lossy().to_string()),
			stdout_file: Some(
				self.stdout()
					.file_name()
					.unwrap()
					.to_string_lossy()
					.to_string(),
			),
			launch_time: utc_timestamp().ok(),
			account: self.account.clone(),
			is_remote: false,
		};
		registry.add_instance(entry);
		registry.write()
	}

	/// Waits for the process to complete
	pub async fn wait(
		mut self,
		plugins: &PluginManager,
		paths: &Paths,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<std::process::ExitStatus> {
		let pid = self.get_pid();
		let mut system = System::new_all();

		// Wait for the process to complete while polling plugins and stdio
		let mut stdio_buf = [0u8; 512];
		let status = loop {
			// Plugins
			let _ = self.hook_handles.poll_all(o).await;

			// Instance stdio
			if !self.is_silent {
				let inst_stdout = match &mut self.inner {
					InstanceHandleInner::Standard { inner, .. } => Some(inner.stdout()),
					InstanceHandleInner::Plugin { stdout_file, .. } => stdout_file.as_mut(),
				};

				// This is non-blocking as the stdout file will have an EoF
				if let Some(inst_stdout) = inst_stdout {
					if let Ok(bytes_read) = inst_stdout.read(&mut stdio_buf) {
						if let Some(output_fn) = &mut self.output_fn {
							output_fn(&stdio_buf[0..bytes_read]);
						} else {
							let _ = self.stdout.write_all(&stdio_buf[0..bytes_read]).await;
						}
					}
				}
			}

			// Update world files
			if let InstanceHandleInner::Standard {
				world_files: Some(world_files),
				..
			} = &mut self.inner
			{
				let _ = world_files.watch(&self.hook_arg, paths, o).await;
			}

			// Check if the instance has exited
			match &mut self.inner {
				InstanceHandleInner::Standard { inner, .. } => {
					if let Ok(Some(status)) = inner.try_wait() {
						break status;
					}
				}
				InstanceHandleInner::Plugin { pid, handles, .. } => {
					if let Some(handles) = handles {
						if let Ok(true) = handles.poll_all(o).await {
							// Propagate errors
							while let Some(handle) = handles.next() {
								handle.result(o).await?;
							}
							break ExitStatus::default();
						}
					} else if let Some(pid) = pid {
						system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
						if !is_process_alive(*pid, &system, false) {
							break ExitStatus::default();
						}
					} else {
						break ExitStatus::default();
					}
				}
			}

			tokio::time::sleep(Duration::from_millis(5)).await;
		};

		// Terminate any sibling processes now that the main one is complete
		self.hook_handles.terminate().await;

		Self::on_stop(
			&self.instance_id,
			pid,
			self.account.as_deref(),
			&self.hook_arg,
			plugins,
			paths,
			o,
		)
		.await?;

		Ok(status)
	}

	/// Kills the process early
	pub async fn kill(
		self,
		plugins: &PluginManager,
		paths: &Paths,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let pid = self.get_pid();

		let _ = self.hook_handles.kill(o).await;
		match self.inner {
			InstanceHandleInner::Standard { mut inner, .. } => {
				let _ = inner.kill();
			}
			InstanceHandleInner::Plugin { pid: Some(pid), .. } => {
				let mut system = System::new_all();
				system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
				if let Some(proc) = system.process(Pid::from(pid as usize)) {
					proc.kill();
				}
			}
			_ => {}
		}

		Self::on_stop(
			&self.instance_id,
			pid,
			self.account.as_deref(),
			&self.hook_arg,
			plugins,
			paths,
			o,
		)
		.await?;

		Ok(())
	}

	/// Gets the internal child process for the game, consuming the
	/// InstanceHandle
	pub fn get_process(self) -> Option<std::process::Child> {
		match self.inner {
			InstanceHandleInner::Standard { inner, .. } => Some(inner.get_process()),
			InstanceHandleInner::Plugin { .. } => None,
		}
	}

	/// Gets the PID of the instance process
	pub fn get_pid(&self) -> Option<u32> {
		match &self.inner {
			InstanceHandleInner::Standard { inner, .. } => Some(inner.get_pid()),
			InstanceHandleInner::Plugin { pid, .. } => *pid,
		}
	}

	/// Set whether the stdio of the instance should be redirected to this process
	pub fn silence_output(&mut self, is_silent: bool) {
		self.is_silent = is_silent;
	}

	/// Sets the output function for this handle to handle stdout in a custom way
	pub fn set_output_fn(&mut self, f: Box<dyn FnMut(&[u8]) + 'static>) {
		self.output_fn = Some(f);
	}

	/// Get the stdout file path for this instance
	pub fn stdout(&self) -> &Path {
		match &self.inner {
			InstanceHandleInner::Standard { inner, .. } => inner.stdout_path(),
			InstanceHandleInner::Plugin { stdout_path, .. } => stdout_path,
		}
	}

	/// Get the stdin file path for this instance
	pub fn stdin(&self) -> Option<&Path> {
		match &self.inner {
			InstanceHandleInner::Standard { inner, .. } => inner.stdin_path(),
			InstanceHandleInner::Plugin { stdin_path, .. } => Some(stdin_path),
		}
	}

	/// Writes to stdin
	pub fn write_stdin(&mut self, data: &[u8]) -> anyhow::Result<()> {
		match &mut self.inner {
			InstanceHandleInner::Standard { inner, .. } => inner
				.write_stdin(data)
				.context("Failed to write to inner stdin"),
			InstanceHandleInner::Plugin { stdin_file, .. } => {
				if let Some(stdin_file) = stdin_file {
					stdin_file
						.write_all(data)
						.context("Failed to write to stdin file")
				} else {
					Ok(())
				}
			}
		}
	}

	/// Function that should be run whenever the instance stops
	async fn on_stop(
		instance_id: &str,
		pid: Option<u32>,
		account: Option<&str>,
		arg: &InstanceLaunchArg,
		plugins: &PluginManager,
		paths: &Paths,
		o: &mut impl NitroOutput,
	) -> anyhow::Result<()> {
		let mut process = o.get_process();
		let msg = translate!(process, Stop);
		process.display(MessageContents::StartProcess(msg));

		// Remove the instance from the registry
		if let Some(pid) = pid {
			let registry = RunningInstanceRegistry::open(paths);
			if let Ok(mut registry) = registry {
				registry.remove_instance(pid, instance_id, account);
				let _ = registry.write();
			}
		}

		// Call on stop hooks
		let mut results = plugins
			.call_hook(OnInstanceStop, arg, paths, process.deref_mut())
			.await
			.context("Failed to call on stop hook")?;
		while let Some(result) = results.next() {
			if let Err(e) = result.result(process.deref_mut()).await {
				process.display(MessageContents::Error(e.to_string()));
			}
		}

		let msg = translate!(process, Stopped);
		process.display(MessageContents::Success(msg));

		Ok(())
	}
}
