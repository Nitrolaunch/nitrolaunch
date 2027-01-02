use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nitrolaunch::{
	config::Config,
	config_crate::instance::InstanceConfig,
	instance_crate::template::{
		ComponentContents, ComponentEdit, ComponentEditMode, ComponentInfo, ComponentLocation,
		ComponentMergeMode, DiscoveredComponent, TemplateComponent, format::ComponentFormat,
	},
	io::paths::Paths,
	shared::{
		control::Control,
		id::{InstanceID, TemplateID},
		output::{MessageContents, NitroOutput, NoOp},
	},
	template::{Template, edit_component, get_component_contents, load_formats},
};
use ratatui::{
	DefaultTerminal, Frame,
	layout::{Constraint, Layout, Rect},
	style::Style,
	symbols,
	text::{Line, Span},
	widgets::{Block, Clear, List, ListItem, ListState, Paragraph},
};
use ratatui_textarea::TextArea;
use tokio::{
	sync::mpsc::{Receiver, Sender},
	task::JoinHandle,
};

use crate::{
	commands::CmdData,
	control::{ControlEditor, ControlEditorEvent},
	output::{TerminalOutput, char_width, icon},
	prompt::{get_key, pick_instance, pick_template},
};

pub async fn run_instance(data: &mut CmdData<'_>, instance: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(false).await?;
	let instance_id = pick_instance(instance, data.config.get())?;

	let (instance_config, instance_dir) = {
		let config = data.config.get();
		let instance = config
			.instances
			.get(&instance_id)
			.context("Instance does not exist")?;
		let dir = instance
			.dir()
			.context("Instance does not have a game directory")?
			.to_owned();
		(instance.config().clone(), dir)
	};

	let mut formats = load_formats(&data.paths, &data.config.get().plugins, data.output).await?;
	formats.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

	let state = State::new(
		data.config.take().unwrap(),
		data.paths.clone(),
		BrowseMode::Instance {
			id: instance_id.to_string(),
			instance_config,
			instance_dir,
		},
		formats,
		data.output.logger(),
	);

	ratatui::run(move |terminal| renderer(terminal, state)).context("Failed to run app")
}

pub async fn run_template(data: &mut CmdData<'_>, template: Option<String>) -> anyhow::Result<()> {
	data.ensure_config(true).await?;
	let config = data.config.get();
	let template_id = pick_template(template, config)?;
	let template = config
		.templates
		.get(&template_id)
		.with_context(|| format!("Unknown template '{template_id}'"))?;
	let components: Arc<[_]> = Arc::from(template.components().to_vec());
	let mut formats = load_formats(&data.paths, &config.plugins, data.output).await?;
	formats.retain(|format| {
		components
			.iter()
			.any(|component| component.format == format.id && component.plugin == format.plugin)
	});
	formats.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

	let state = State::new(
		data.config.take().unwrap(),
		data.paths.clone(),
		BrowseMode::Template {
			id: template_id.to_string(),
			components,
		},
		formats,
		data.output.logger(),
	);

	ratatui::run(move |terminal| renderer(terminal, state)).context("Failed to run app")
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ComponentPath {
	format_id: String,
	plugin: Option<String>,
	path: String,
}

impl ComponentPath {
	fn for_format(format: &ComponentFormat, path: String) -> Self {
		Self {
			format_id: format.id.clone(),
			plugin: format.plugin.clone(),
			path,
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
	Formats,
	Components,
}

#[derive(Clone)]
enum BrowseMode {
	Instance {
		id: String,
		instance_config: InstanceConfig,
		instance_dir: PathBuf,
	},
	Template {
		id: String,
		components: Arc<[TemplateComponent]>,
	},
}

#[derive(Clone)]
enum ComponentSet {
	Discovered(Arc<[DiscoveredComponent]>),
	Template(Arc<[(TemplateComponent, ComponentInfo)]>),
	Explored(Arc<[ComponentInfo]>),
}

impl ComponentSet {
	fn is_empty(&self) -> bool {
		match self {
			ComponentSet::Discovered(components) => components.is_empty(),
			ComponentSet::Template(components) => components.is_empty(),
			ComponentSet::Explored(components) => components.is_empty(),
		}
	}
}

struct State {
	o: TerminalOutput,
	worker: JoinHandle<()>,
	worker_state: WorkerState,
	worker_state_rx: Receiver<WorkerState>,
	task_tx: Sender<Task>,
	results_rx: Receiver<ComponentResult>,
	edit_results_rx: Receiver<EditResult>,
	popup: Option<Popup>,
	formats: Vec<ComponentFormat>,
	instances: Vec<PopupItem>,
	templates: Vec<PopupItem>,
	format_list_state: ListState,
	component_list_state: ListState,
	focus: Focus,
	path: String,
	mode: BrowseMode,
	components: ComponentSet,
	component_selection_stack: Vec<usize>,
	cache: HashMap<ComponentPath, ComponentSet>,
	loading_path: Option<ComponentPath>,
	edit_target: Option<EditTarget>,
}

impl State {
	fn new(
		config: Config,
		paths: Paths,
		mode: BrowseMode,
		formats: Vec<ComponentFormat>,
		o: TerminalOutput,
	) -> Self {
		let (state_tx, worker_state_rx) = tokio::sync::mpsc::channel(8);
		let (task_tx, task_rx) = tokio::sync::mpsc::channel(8);
		let (results_tx, results_rx) = tokio::sync::mpsc::channel(8);
		let (edit_results_tx, edit_results_rx) = tokio::sync::mpsc::channel(8);
		let mut instances: Vec<_> = config
			.instances
			.iter()
			.filter(|(id, instance)| {
				!matches!(&mode, BrowseMode::Instance { id: source, .. } if source == id.as_ref())
					&& instance.dir().is_some()
			})
			.map(|(id, instance)| PopupItem {
				id: id.to_string(),
				label: instance
					.config()
					.name
					.as_deref()
					.map_or_else(|| id.to_string(), |name| format!("{name} ({id})")),
			})
			.collect();
		let mut templates: Vec<_> = config
			.templates
			.iter()
			.map(|(id, template)| {
				let name = template.config().instance.name.as_deref();
				PopupItem {
					id: id.to_string(),
					label: name.map_or_else(|| id.to_string(), |name| format!("{name} ({id})")),
				}
			})
			.collect();
		instances.sort_by(|left, right| left.label.to_lowercase().cmp(&right.label.to_lowercase()));
		templates.sort_by(|left, right| left.label.to_lowercase().cmp(&right.label.to_lowercase()));
		let worker = tokio::spawn(worker_thread(
			config,
			paths,
			mode.clone(),
			state_tx,
			task_rx,
			results_tx,
			edit_results_tx,
			o.logger(),
		));

		let mut format_list_state = ListState::default();
		format_list_state.select_first();
		let mut component_list_state = ListState::default();
		component_list_state.select_first();

		let mut state = Self {
			o,
			worker,
			worker_state: WorkerState::Idle,
			worker_state_rx,
			task_tx,
			results_rx,
			edit_results_rx,
			popup: None,
			formats,
			instances,
			templates,
			format_list_state,
			component_list_state,
			focus: Focus::Components,
			path: String::new(),
			mode,
			components: ComponentSet::Discovered(Arc::default()),
			component_selection_stack: Vec::new(),
			cache: HashMap::new(),
			loading_path: None,
			edit_target: None,
		};
		state.fetch_components();
		state
	}

	fn selected_format(&self) -> Option<&ComponentFormat> {
		self.format_list_state
			.selected()
			.and_then(|selected| self.formats.get(selected))
	}

	fn selected_component_info(&self) -> Option<&ComponentInfo> {
		let selected = self.component_list_state.selected()?;
		match &self.components {
			ComponentSet::Discovered(components) => {
				components.get(selected).map(|component| &component.info)
			}
			ComponentSet::Template(components) => components.get(selected).map(|(_, info)| info),
			ComponentSet::Explored(components) => components.get(selected),
		}
	}

	fn selected_component(&self) -> Option<&TemplateComponent> {
		let selected = self.component_list_state.selected()?;
		match &self.components {
			ComponentSet::Template(components) => {
				components.get(selected).map(|(component, _)| component)
			}
			_ => None,
		}
	}

	fn current_key(&self) -> Option<ComponentPath> {
		self.selected_format()
			.map(|format| ComponentPath::for_format(format, self.cache_path()))
	}

	fn cache_path(&self) -> String {
		match &self.mode {
			BrowseMode::Template { .. } if !self.component_selection_stack.is_empty() => {
				format!("{}:{}", self.component_selection_stack[0], self.path)
			}
			_ => self.path.clone(),
		}
	}

	fn fetch_components(&mut self) {
		let Some(format) = self.selected_format().cloned() else {
			self.components = ComponentSet::Discovered(Arc::default());
			return;
		};
		let key = ComponentPath::for_format(&format, self.cache_path());
		if let Some(components) = self.cache.get(&key) {
			self.components = components.clone();
			self.loading_path = None;
			return;
		}

		self.components = ComponentSet::Discovered(Arc::default());
		self.loading_path = Some(key.clone());
		let task = match &self.mode {
			BrowseMode::Instance { .. } => Task::Discover { format, key },
			BrowseMode::Template { components, .. }
				if !self.component_selection_stack.is_empty() =>
			{
				let root_index = self.component_selection_stack[0];
				let component = components
					.iter()
					.filter(|component| {
						component.format == format.id && component.plugin == format.plugin
					})
					.nth(root_index)
					.cloned();
				let Some(component) = component else {
					self.components = ComponentSet::Template(Arc::default());
					self.loading_path = None;
					self.worker_state = WorkerState::Error(
						"Selected template component is no longer available".to_string(),
					);
					return;
				};
				Task::Explore {
					component,
					subpath: (!self.path.is_empty()).then(|| self.path.clone()),
					key,
				}
			}
			BrowseMode::Template { components, .. } => {
				let components = components
					.iter()
					.filter(|component| {
						component.format == format.id && component.plugin == format.plugin
					})
					.cloned()
					.collect();
				Task::Inspect { components, key }
			}
		};
		let _ = self.task_tx.try_send(task);
	}

	fn move_format_selection(&mut self, down: bool) {
		let len = self.formats.len();
		if len == 0 {
			return;
		}

		let current = self.format_list_state.selected().unwrap_or(0).min(len - 1);
		let selected = bounded_format_index(current, len, down).unwrap();
		if selected != current {
			self.format_list_state.select(Some(selected));
			self.path.clear();
			self.component_selection_stack.clear();
			self.component_list_state.select_first();
			self.fetch_components();
		}
	}

	fn enter_selected_component(&mut self) {
		let Some(index) = self.component_list_state.selected() else {
			return;
		};
		match &self.mode {
			BrowseMode::Instance { .. } => {
				let ComponentSet::Discovered(components) = &self.components else {
					return;
				};
				let Some(component) = components.get(index) else {
					return;
				};
				if component.has_children {
					self.component_selection_stack.push(index);
					self.path = component.info.path.clone();
					self.component_list_state.select_first();
					self.fetch_components();
				}
			}
			BrowseMode::Template { .. } => {
				match &self.components {
					ComponentSet::Template(components) => {
						let Some((_, info)) = components.get(index) else {
							return;
						};
						if info.edit_mode != Some(ComponentEditMode::Explore) {
							return;
						}
						self.component_selection_stack.push(index);
						self.path.clear();
					}
					ComponentSet::Explored(components) => {
						let Some(info) = components.get(index) else {
							return;
						};
						if info.edit_mode != Some(ComponentEditMode::Explore) {
							return;
						}
						self.component_selection_stack.push(index);
						self.path = info.path.clone();
					}
					ComponentSet::Discovered(_) => return,
				};
				self.component_list_state.select_first();
				self.fetch_components();
			}
		}
	}

	fn is_editable(&self) -> bool {
		let selected = self.component_list_state.selected();
		match (&self.mode, &self.components) {
			(BrowseMode::Instance { .. }, ComponentSet::Discovered(components)) => selected
				.and_then(|index| components.get(index))
				.is_some_and(|component| {
					!component.has_children && component.info.edit_mode.is_some()
				}),
			(BrowseMode::Template { .. }, ComponentSet::Template(components)) => selected
				.and_then(|index| components.get(index))
				.is_some_and(|(_, info)| info.edit_mode.is_some()),
			(BrowseMode::Template { .. }, ComponentSet::Explored(components)) => selected
				.and_then(|index| components.get(index))
				.is_some_and(|info| info.edit_mode.is_some()),
			_ => false,
		}
	}

	fn is_removable(&self) -> bool {
		self.selected_remove_target().is_some()
	}

	fn selected_transfer_component(&self) -> Option<TemplateComponent> {
		let (BrowseMode::Instance { .. }, ComponentSet::Discovered(components)) =
			(&self.mode, &self.components)
		else {
			return None;
		};
		let format = self.selected_format()?;
		let component = components.get(self.component_list_state.selected()?)?;
		Some(TemplateComponent {
			path: component.info.path.clone(),
			format: format.id.clone(),
			plugin: format.plugin.clone(),
			name: component.info.name.clone(),
			merge_mode: None,
			hash: String::new(),
			side: None,
		})
	}

	fn prompt_include_component(&mut self) {
		let Some(component) = self.selected_transfer_component() else {
			return;
		};
		let mut selection = ListState::default();
		selection.select_first();
		self.popup = Some(Popup::SelectIncludeTarget {
			component,
			selection,
		});
	}

	fn prompt_copy_component(&mut self) {
		let Some(component) = self.selected_transfer_component() else {
			return;
		};
		let Some(format) = self.selected_format() else {
			return;
		};
		let mut modes: Vec<_> = format
			.merge_modes
			.iter()
			.map(|(mode, description)| (*mode, description.clone()))
			.collect();
		modes.sort_by(|(left, _), (right, _)| merge_mode_label(left).cmp(merge_mode_label(right)));
		let mut selection = ListState::default();
		selection.select_first();
		self.popup = Some(Popup::SelectCopyTarget {
			component,
			modes,
			selection,
		});
	}

	fn edit_selected_component(&mut self) {
		if !self.is_editable() || self.edit_target.is_some() || self.popup.is_some() {
			return;
		}

		let format = self.selected_format().cloned();
		let Some(format) = format else {
			return;
		};

		let target = match (&self.mode, &self.components) {
			(BrowseMode::Instance { .. }, ComponentSet::Discovered(components)) => {
				let Some(component) = self
					.component_list_state
					.selected()
					.and_then(|index| components.get(index))
					.filter(|component| !component.has_children)
				else {
					return;
				};
				EditTarget {
					component: TemplateComponent {
						path: component.info.path.clone(),
						format: format.id,
						plugin: format.plugin,
						name: component.info.name.clone(),
						merge_mode: None,
						hash: String::new(),
						side: None,
					},
					subpath: None,
					name: component
						.info
						.name
						.clone()
						.unwrap_or_else(|| component.info.path.clone()),
				}
			}
			(BrowseMode::Template { .. }, ComponentSet::Template(components)) => {
				let Some((component, info)) = self
					.component_list_state
					.selected()
					.and_then(|index| components.get(index))
					.filter(|(_, info)| {
						info.edit_mode
							.is_some_and(|x| x != ComponentEditMode::Explore)
					})
				else {
					return;
				};
				EditTarget {
					component: component.clone(),
					subpath: None,
					name: info
						.name
						.clone()
						.or_else(|| component.name.clone())
						.unwrap_or_else(|| info.path.clone()),
				}
			}
			(BrowseMode::Template { components, .. }, ComponentSet::Explored(infos)) => {
				let Some(info) = self
					.component_list_state
					.selected()
					.and_then(|index| infos.get(index))
					.filter(|info| {
						info.edit_mode
							.is_some_and(|x| x != ComponentEditMode::Explore)
					})
				else {
					return;
				};
				let Some(root_index) = self.component_selection_stack.first().copied() else {
					return;
				};
				let Some(component) = components
					.iter()
					.filter(|component| {
						component.format == format.id && component.plugin == format.plugin
					})
					.nth(root_index)
					.cloned()
				else {
					return;
				};
				EditTarget {
					component,
					subpath: Some(info.path.clone()),
					name: info.name.clone().unwrap_or_else(|| info.path.clone()),
				}
			}
			_ => return,
		};

		let _ = self.task_tx.try_send(Task::GetContents(target));
	}

	fn prompt_remove_selected_component(&mut self) {
		if self.popup.is_some() {
			return;
		}
		let Some(target) = self.selected_remove_target() else {
			return;
		};
		self.popup = Some(Popup::RemoveConfirmation(target));
	}

	fn selected_remove_target(&self) -> Option<EditTarget> {
		let format = self.selected_format()?;
		let index = self.component_list_state.selected()?;
		match (&self.mode, &self.components) {
			(BrowseMode::Instance { .. }, ComponentSet::Discovered(components)) => {
				let component = components.get(index)?;
				Some(EditTarget {
					component: TemplateComponent {
						path: component.info.path.clone(),
						format: format.id.clone(),
						plugin: format.plugin.clone(),
						name: component.info.name.clone(),
						merge_mode: Some(ComponentMergeMode::Replace),
						hash: String::new(),
						side: None,
					},
					subpath: None,
					name: String::new(),
				})
			}
			(BrowseMode::Template { .. }, ComponentSet::Template(components)) => {
				let (component, _) = components.get(index)?;
				Some(EditTarget {
					component: component.clone(),
					subpath: None,
					name: String::new(),
				})
			}
			(BrowseMode::Template { components, .. }, ComponentSet::Explored(infos)) => {
				let info = infos.get(index)?;
				let root_index = self.component_selection_stack.first().copied()?;
				let component = components
					.iter()
					.filter(|component| {
						component.format == format.id && component.plugin == format.plugin
					})
					.nth(root_index)?;
				Some(EditTarget {
					component: component.clone(),
					subpath: Some(info.path.clone()),
					name: String::new(),
				})
			}
			_ => None,
		}
	}

	fn confirm_remove_selected_component(&mut self) {
		let Some(Popup::RemoveConfirmation(target)) = self.popup.take() else {
			return;
		};
		let _ = self.task_tx.try_send(Task::RemoveComponent(target));
	}

	fn handle_edit_result(&mut self, result: EditResult) {
		match result {
			EditResult::Contents { target, contents } => match contents {
				ComponentContents::Control { schema, value } => {
					let control = Control {
						id: String::new(),
						name: target.name.clone(),
						schema,
						..Control::default()
					};
					match ControlEditor::new(control, Some(value)) {
						Ok(editor) => {
							self.edit_target = Some(target);
							self.popup = Some(Popup::Editor(Editor::Control(editor)));
							self.worker_state = WorkerState::Success;
						}
						Err(error) => {
							self.worker_state = WorkerState::Error(error.to_string());
						}
					}
				}
				ComponentContents::Text(contents) => {
					self.edit_target = Some(target);
					self.popup = Some(Popup::Editor(Editor::Text(TextArea::new(
						contents.split('\n').map(str::to_owned).collect(),
					))));
				}
				ComponentContents::Explore(_) => {}
			},
			EditResult::Saved => {
				if self.edit_target.is_none() {
					return;
				}
				if let Some(key) = self.current_key() {
					self.cache.remove(&key);
				}
				self.fetch_components();
				self.edit_target = None;
				self.popup = None;
			}
			EditResult::Removed(template_components) => {
				if let (BrowseMode::Template { components, .. }, Some(template_components)) =
					(&mut self.mode, template_components)
				{
					*components = Arc::from(template_components);
				}
				if let Some(key) = self.current_key() {
					self.cache.remove(&key);
				}
				self.fetch_components();
			}
		}
	}

	fn handle_editor_key(&mut self, key: KeyEvent) {
		let Some(Popup::Editor(editor)) = self.popup.as_mut() else {
			return;
		};
		let action = match editor {
			Editor::Control(editor) => match editor.handle_key(key) {
				ControlEditorEvent::Pending => EditorAction::Pending,
				ControlEditorEvent::Cancel => EditorAction::Cancel,
				ControlEditorEvent::Save(value) => {
					EditorAction::Save(ComponentEdit::Control(value))
				}
			},
			Editor::Text(editor) => match key.code {
				KeyCode::Esc => EditorAction::Cancel,
				KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
					EditorAction::Save(ComponentEdit::Text(editor.lines().join("\n")))
				}
				_ => {
					editor.input(key);
					EditorAction::Pending
				}
			},
		};

		match action {
			EditorAction::Pending => {}
			EditorAction::Cancel => {
				self.popup = None;
				self.edit_target = None;
			}
			EditorAction::Save(edit) => {
				let Some(target) = &self.edit_target else {
					return;
				};
				self.popup = None;
				let _ = self.task_tx.try_send(Task::EditContents {
					target: target.clone(),
					edit,
				});
			}
		}
	}

	fn handle_popup_key(&mut self, key: KeyEvent) {
		if matches!(self.popup.as_ref(), Some(Popup::Editor(_))) {
			self.handle_editor_key(key);
			return;
		}
		if let Some(Popup::RemoveConfirmation(_)) = &self.popup {
			match key.code {
				KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
					self.confirm_remove_selected_component();
				}
				KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
					self.popup = None;
				}
				_ => {}
			}
			return;
		}

		if matches!(key.code, KeyCode::Up | KeyCode::Char('k')) {
			if let Some(selection) = self.popup.as_mut().and_then(Popup::selection_mut) {
				selection.select_previous();
			}
			return;
		}
		if matches!(key.code, KeyCode::Down | KeyCode::Char('j')) {
			if let Some(selection) = self.popup.as_mut().and_then(Popup::selection_mut) {
				selection.select_next();
			}
			return;
		}
		if key.code == KeyCode::Esc {
			self.popup = None;
			return;
		}
		if key.code != KeyCode::Enter {
			return;
		}

		let Some(popup) = self.popup.take() else {
			return;
		};
		match popup {
			Popup::SelectIncludeTarget {
				component,
				selection,
			} => {
				if let Some(template_id) = selection
					.selected()
					.and_then(|index| self.templates.get(index))
					.map(|item| item.id.clone())
				{
					let Some(format) = self.formats.iter().find(|format| {
						format.id == component.format && format.plugin == component.plugin
					}) else {
						return;
					};
					let _ = self.task_tx.try_send(Task::Include {
						component,
						template_id,
						format: format.clone(),
					});
				}
			}
			Popup::SelectCopyTarget {
				component,
				modes,
				selection,
			} => {
				if let Some(instance_id) = selection
					.selected()
					.and_then(|index| self.instances.get(index))
					.map(|item| item.id.clone())
				{
					let mut selection = ListState::default();
					selection.select_first();
					self.popup = Some(Popup::SelectMergeMode {
						component,
						instance_id,
						modes,
						selection,
					});
				}
			}
			Popup::SelectMergeMode {
				component,
				instance_id,
				modes,
				selection,
			} => {
				if let Some((merge_mode, _)) = selection.selected().and_then(|i| modes.get(i)) {
					let _ = self.task_tx.try_send(Task::Copy {
						component,
						instance_id,
						merge_mode: *merge_mode,
					});
				}
			}
			_ => {}
		}
	}

	fn navigate_parent(&mut self) {
		if matches!(self.mode, BrowseMode::Template { .. }) {
			let Some(selected_index) = self.component_selection_stack.pop() else {
				return;
			};
			if self.component_selection_stack.is_empty() {
				self.path.clear();
			} else {
				self.path = parent_component_path(&self.path).unwrap_or_default();
			}
			self.component_list_state.select(Some(selected_index));
			self.fetch_components();
			return;
		}
		let Some(parent) = parent_component_path(&self.path) else {
			return;
		};
		self.path = parent;
		self.component_list_state
			.select(Some(self.component_selection_stack.pop().unwrap_or(0)));
		self.fetch_components();
	}

	fn can_navigate_parent(&self) -> bool {
		match &self.mode {
			BrowseMode::Instance { .. } => !self.path.is_empty(),
			BrowseMode::Template { .. } => !self.component_selection_stack.is_empty(),
		}
	}
}

impl Drop for State {
	fn drop(&mut self) {
		self.worker.abort();
	}
}

fn bounded_format_index(current: usize, len: usize, down: bool) -> Option<usize> {
	if len == 0 {
		return None;
	}
	let current = current.min(len - 1);
	Some(if down {
		current.saturating_add(1).min(len - 1)
	} else {
		current.saturating_sub(1)
	})
}

fn parent_component_path(path: &str) -> Option<String> {
	let trimmed = path.trim_end_matches(['/', ':']);
	if trimmed.is_empty() {
		return None;
	}
	let separator = trimmed
		.char_indices()
		.rev()
		.find(|(_, character)| matches!(character, '/' | ':'))
		.map(|(index, _)| index);
	Some(separator.map_or_else(String::new, |index| trimmed[..index].to_string()))
}

fn renderer(terminal: &mut DefaultTerminal, mut state: State) -> anyhow::Result<()> {
	terminal.draw(|frame| render(frame, &mut state))?;

	loop {
		let mut should_render = false;

		if let Ok(worker_state) = state.worker_state_rx.try_recv() {
			if let WorkerState::Error(e) = &worker_state {
				state.o.display(MessageContents::Error(e.clone()));
			}
			state.worker_state = worker_state;
			should_render = true;
		}
		if let Ok((key, components)) = state.results_rx.try_recv() {
			if state.loading_path.as_ref() == Some(&key) {
				state.loading_path = None;
			}
			state.cache.insert(key.clone(), components.clone());
			if state.current_key().as_ref() == Some(&key) {
				state.components = components;
			}
			should_render = true;
		}
		if let Ok(result) = state.edit_results_rx.try_recv() {
			state.handle_edit_result(result);
			should_render = true;
		}

		if let Some(key) = get_key()? {
			should_render = true;
			if state.popup.is_some() {
				state.handle_popup_key(key);
			} else {
				match key.code {
					KeyCode::Char('q') => break,
					KeyCode::Tab => {
						state.focus = match state.focus {
							Focus::Formats => Focus::Components,
							Focus::Components => Focus::Formats,
						};
					}
					KeyCode::Up | KeyCode::Char('k') => match state.focus {
						Focus::Formats => state.move_format_selection(false),
						Focus::Components => state.component_list_state.select_previous(),
					},
					KeyCode::Down | KeyCode::Char('j') => match state.focus {
						Focus::Formats => state.move_format_selection(true),
						Focus::Components => state.component_list_state.select_next(),
					},
					KeyCode::Left | KeyCode::Char('h') => {
						if state.focus == Focus::Components {
							state.navigate_parent()
						}
					}
					KeyCode::Right | KeyCode::Char('l') => {
						if state.focus == Focus::Components {
							state.enter_selected_component()
						}
					}
					KeyCode::Enter => match state.focus {
						Focus::Formats => state.focus = Focus::Components,
						Focus::Components => state.enter_selected_component(),
					},
					KeyCode::Char('e') => {
						if state.focus == Focus::Components {
							state.edit_selected_component()
						}
					}
					KeyCode::Char('r') => {
						if state.focus == Focus::Components {
							state.prompt_remove_selected_component()
						}
					}
					KeyCode::Char('i') => {
						if state.focus == Focus::Components {
							state.prompt_include_component()
						}
					}
					KeyCode::Char('c') => {
						if state.focus == Focus::Components {
							state.prompt_copy_component()
						}
					}
					KeyCode::Backspace => state.navigate_parent(),
					KeyCode::Esc => match state.focus {
						Focus::Components if state.can_navigate_parent() => state.navigate_parent(),
						Focus::Components => state.focus = Focus::Formats,
						Focus::Formats => break,
					},
					_ => {}
				}
			}
		}

		if should_render {
			terminal.draw(|frame| render(frame, &mut state))?;
		}
	}
	Ok(())
}

fn render(frame: &mut Frame, state: &mut State) {
	let layout = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]);
	let [body, status_area] = frame.area().layout(&layout);
	let panes = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(4)]);
	let [formats_area, components_area] = body.layout(&panes);

	let formats_block = browser_block("Formats", state.focus == Focus::Formats);
	let formats_inner = formats_block.inner(formats_area);
	frame.render_widget(formats_block, formats_area);
	let format_items = state.formats.iter().map(|format| {
		let ico = format.icon.map(icon).unwrap_or("◇");
		ListItem::new(Line::from(vec![
			Span::raw(format!("{ico} ")),
			Span::raw(format.plural_name.clone()),
		]))
	});
	let formats = List::default()
		.items(format_items)
		.highlight_symbol("> ")
		.highlight_style(Style::new().green());
	frame.render_stateful_widget(formats, formats_inner, &mut state.format_list_state);

	let components_title = match &state.mode {
		BrowseMode::Instance { .. } => {
			let path = if state.path.is_empty() {
				"/"
			} else {
				&state.path
			};
			format!("Components in {path}")
		}
		BrowseMode::Template { id, components, .. }
			if !state.component_selection_stack.is_empty() =>
		{
			let root_index = state.component_selection_stack[0];
			let root_name = state.selected_format().and_then(|format| {
				components
					.iter()
					.filter(|component| {
						component.format == format.id && component.plugin == format.plugin
					})
					.nth(root_index)
			});
			let root_name = root_name.map_or("component", |component| {
				component.name.as_deref().unwrap_or(&component.path)
			});
			if state.path.is_empty() {
				format!("Components in {root_name}")
			} else {
				format!("Components in {root_name}/{}", state.path)
			}
		}
		BrowseMode::Template { id, .. } => format!("Components in template {id}"),
	};

	let [components_area, details_area] = components_area.layout(&Layout::vertical([
		Constraint::Fill(1),
		Constraint::Length(1),
	]));
	let components_block = browser_block(&components_title, state.focus == Focus::Components);
	let components_inner = components_block.inner(components_area);
	frame.render_widget(components_block, components_area);
	if state.loading_path.is_some() {
		frame.render_widget(
			Paragraph::new("Loading components...").centered(),
			components_inner,
		);
	} else if state.components.is_empty() {
		frame.render_widget(Paragraph::new("Empty").centered(), components_inner);
	} else {
		let items = match &state.components {
			ComponentSet::Discovered(components) => {
				discovered_component_items(components, components_inner.width)
			}
			ComponentSet::Template(components) => {
				template_component_items(components, components_inner.width)
			}
			ComponentSet::Explored(components) => {
				explored_component_items(components, components_inner.width)
			}
		};
		let components = List::default()
			.items(items)
			.highlight_symbol("> ")
			.highlight_style(Style::new().green());
		frame.render_stateful_widget(
			components,
			components_inner,
			&mut state.component_list_state,
		);

		let [description_area, merge_mode_area] = details_area.layout(&Layout::horizontal([
			Constraint::Fill(1),
			Constraint::Length(16),
		]));
		let description = state
			.selected_component_info()
			.and_then(|info| info.description.as_deref())
			.unwrap_or_default();
		let merge_mode = state
			.selected_component()
			.and_then(|x| x.merge_mode)
			.map(|mode| merge_mode_label(&mode))
			.unwrap_or_default();
		frame.render_widget(Paragraph::new(description), description_area);
		frame.render_widget(Paragraph::new(merge_mode).right_aligned(), merge_mode_area);
	}

	let hint = match state.focus {
		Focus::Formats => "k/j: up/down; tab/enter: focus components; esc/q: quit",
		Focus::Components if matches!(state.popup.as_ref(), Some(Popup::RemoveConfirmation(_))) => {
			"y/enter: confirm removal; n/esc: cancel"
		}
		Focus::Components
			if matches!(
				state.popup.as_ref(),
				Some(
					Popup::SelectIncludeTarget { .. }
						| Popup::SelectCopyTarget { .. }
						| Popup::SelectMergeMode { .. }
				)
			) =>
		{
			"k/j: up/down; enter: select; esc: cancel"
		}
		Focus::Components if state.is_removable() && state.is_editable() => {
			"k/j: up/down; enter/l: open; esc/h: return; e: edit; r: remove; tab: formats"
		}
		Focus::Components if state.is_removable() => {
			"k/j: up/down; enter/l: open; esc/h: return; r: remove; tab: formats"
		}
		Focus::Components if state.is_editable() => {
			"k/j: up/down; enter/l: open; esc/h: return; e: edit; tab: formats"
		}
		Focus::Components => "k/j: up/down; enter/l: open; esc/h: return; tab: formats",
	};
	let hint = if matches!(&state.mode, BrowseMode::Instance { .. })
		&& state.focus == Focus::Components
		&& state.popup.is_none()
	{
		format!("{hint}; i: include; c: copy")
	} else {
		hint.to_string()
	};
	let worker_status = match &state.worker_state {
		WorkerState::Idle => Paragraph::new("Idle").style(Style::new().gray()),
		WorkerState::Running => Paragraph::new("Running"),
		WorkerState::Success => Paragraph::new("Success").style(Style::new().light_green()),
		WorkerState::Error(..) => Paragraph::new("Failed. Check logs.").style(Style::new().red()),
	};
	let status_layout = Layout::horizontal([Constraint::Fill(4), Constraint::Fill(1)]);
	let [hint_area, worker_area] = status_area.layout(&status_layout);
	frame.render_widget(Paragraph::new(hint), hint_area);
	frame.render_widget(worker_status.right_aligned(), worker_area);
	if let Some(popup) = &mut state.popup {
		render_popup(
			frame,
			popup,
			&state.instances,
			&state.templates,
			state
				.edit_target
				.as_ref()
				.map(|target| target.name.as_str()),
			components_area,
		);
	}
}

fn render_popup(
	frame: &mut Frame<'_>,
	popup: &mut Popup,
	instances: &[PopupItem],
	templates: &[PopupItem],
	edit_name: Option<&str>,
	text_editor_area: Rect,
) {
	match popup {
		Popup::Editor(Editor::Control(editor)) => editor.render(frame, frame.area()),
		Popup::Editor(Editor::Text(editor)) => render_text_editor(
			frame,
			editor,
			text_editor_area,
			edit_name.unwrap_or("component"),
		),
		Popup::RemoveConfirmation(target) => render_remove_confirmation(frame, target),
		Popup::SelectIncludeTarget { selection, .. } => render_selection_popup(
			frame,
			"Include component in template",
			instances_or_templates(templates),
			selection,
			1,
		),
		Popup::SelectCopyTarget { selection, .. } => render_selection_popup(
			frame,
			"Copy component to instance",
			instances_or_templates(instances),
			selection,
			1,
		),
		Popup::SelectMergeMode {
			modes, selection, ..
		} => {
			let items = modes
				.iter()
				.map(|(mode, description)| {
					ListItem::new(vec![
						Line::raw(merge_mode_label(mode)),
						Line::from(Span::styled(description.clone(), Style::new().gray())),
					])
				})
				.collect();
			render_selection_popup(frame, "Select merge mode", items, selection, 2);
		}
	}
}

fn instances_or_templates(items: &[PopupItem]) -> Vec<ListItem<'static>> {
	items
		.iter()
		.map(|item| ListItem::new(item.label.clone()))
		.collect()
}

fn render_selection_popup(
	frame: &mut Frame<'_>,
	title: &str,
	items: Vec<ListItem<'static>>,
	selection: &mut ListState,
	item_height: u16,
) {
	let area = frame.area();
	let width = area.width.min(72);
	let height = area.height.min(
		(items.len() as u16)
			.saturating_mul(item_height)
			.saturating_add(4)
			.max(6),
	);
	let popup = Rect::new(
		area.x + area.width.saturating_sub(width) / 2,
		area.y + area.height.saturating_sub(height) / 2,
		width,
		height,
	);
	let block = rounded_block().title(title);
	let inner = block.inner(popup);
	frame.render_widget(Clear, popup);
	frame.render_widget(block, popup);
	if items.is_empty() {
		frame.render_widget(Paragraph::new("No available targets").centered(), inner);
	} else {
		let list = List::new(items)
			.highlight_symbol("> ")
			.highlight_style(Style::new().green());
		frame.render_stateful_widget(list, inner, selection);
	}
}

fn render_remove_confirmation(frame: &mut Frame<'_>, target: &EditTarget) {
	let area = frame.area();
	let width = area.width.min(64);
	let height = area.height.min(3);
	let popup = Rect::new(
		area.x + area.width.saturating_sub(width) / 2,
		area.y + area.height.saturating_sub(height) / 2,
		width,
		height,
	);
	let path = target.subpath.as_ref().map_or_else(
		|| target.component.path.clone(),
		|subpath| format!("{}/{subpath}", target.component.path),
	);
	let block = rounded_block().title("Confirm removal");
	let inner = block.inner(popup);
	frame.render_widget(Clear, popup);
	frame.render_widget(block, popup);
	frame.render_widget(
		Paragraph::new(format!("Remove {path}? y/enter yes; n/esc no")).centered(),
		inner,
	);
}

fn render_text_editor(frame: &mut Frame<'_>, editor: &TextArea<'static>, area: Rect, name: &str) {
	let [editor_area, hint_area] = area.layout(&Layout::vertical([
		Constraint::Fill(1),
		Constraint::Length(1),
	]));
	let block = rounded_block().title(format!("Edit {name}"));
	let inner = block.inner(editor_area);
	frame.render_widget(Clear, editor_area);
	frame.render_widget(block, editor_area);
	frame.render_widget(editor, inner);
	frame.render_widget(Paragraph::new("ctrl+s to save; esc to cancel"), hint_area);
}

fn browser_block<'a>(title: &'a str, focused: bool) -> Block<'a> {
	let block = rounded_block().title(title);
	if focused {
		block.border_style(Style::new().green())
	} else {
		block.border_style(Style::new().gray())
	}
}

fn discovered_component_items(
	components: &[DiscoveredComponent],
	width: u16,
) -> Vec<ListItem<'static>> {
	components
		.iter()
		.map(|component| {
			component_item(
				&component.info,
				component
					.info
					.name
					.as_deref()
					.unwrap_or(&component.info.path),
				if component.has_children { "▸" } else { "·" },
				width,
				component.has_children,
			)
		})
		.collect()
}

fn explored_component_items(components: &[ComponentInfo], width: u16) -> Vec<ListItem<'static>> {
	components
		.iter()
		.map(|info| {
			component_item(
				info,
				info.name.as_deref().unwrap_or(&info.path),
				if info.edit_mode == Some(ComponentEditMode::Explore) {
					"▸"
				} else {
					"·"
				},
				width,
				info.edit_mode == Some(ComponentEditMode::Explore),
			)
		})
		.collect()
}

fn template_component_items(
	components: &[(TemplateComponent, ComponentInfo)],
	width: u16,
) -> Vec<ListItem<'static>> {
	components
		.iter()
		.map(|(component, info)| {
			component_item(
				info,
				&component.path,
				if info.edit_mode == Some(ComponentEditMode::Explore) {
					"▸"
				} else {
					"·"
				},
				width,
				info.edit_mode == Some(ComponentEditMode::Explore),
			)
		})
		.collect()
}

fn merge_mode_label(mode: &ComponentMergeMode) -> &'static str {
	match mode {
		ComponentMergeMode::MergeUnder => "Merge under",
		ComponentMergeMode::MergeOver => "Merge over",
		ComponentMergeMode::Replace => "Replace",
		ComponentMergeMode::Skip => "Skip",
		ComponentMergeMode::Append => "Append",
		ComponentMergeMode::Prepend => "Prepend",
	}
}

fn component_item(
	info: &ComponentInfo,
	name: &str,
	fallback_icon: &str,
	width: u16,
	has_children: bool,
) -> ListItem<'static> {
	let width = width as usize;
	let ico = info.icon.map(icon).unwrap_or(fallback_icon);
	let preview = info.preview.as_deref().unwrap_or_default();
	let ico_name = format!("{ico} {name}");
	let ico_name_width = ico_name.chars().map(char_width).sum::<usize>();
	let preview_width = preview.chars().map(char_width).sum::<usize>();
	// IDK why this +2 is needed but without it the preview gets cut off
	let padding_width = width.saturating_sub(ico_name_width + preview_width + 2);
	let padding = if preview.is_empty() {
		String::new()
	} else {
		" ".repeat(padding_width)
	};
	let ico_name = if has_children {
		Span::styled(ico_name, Style::new().bold().underlined())
	} else {
		Span::raw(ico_name)
	};
	ListItem::new(Line::from(vec![
		ico_name,
		Span::raw(padding),
		Span::styled(preview.to_owned(), Style::new().gray()),
	]))
}

struct PopupItem {
	id: String,
	label: String,
}

enum Popup {
	Editor(Editor),
	RemoveConfirmation(EditTarget),
	SelectIncludeTarget {
		component: TemplateComponent,
		selection: ListState,
	},
	SelectCopyTarget {
		component: TemplateComponent,
		modes: Vec<(ComponentMergeMode, String)>,
		selection: ListState,
	},
	SelectMergeMode {
		component: TemplateComponent,
		instance_id: String,
		modes: Vec<(ComponentMergeMode, String)>,
		selection: ListState,
	},
}

impl Popup {
	fn selection_mut(&mut self) -> Option<&mut ListState> {
		match self {
			Self::SelectIncludeTarget { selection, .. }
			| Self::SelectCopyTarget { selection, .. }
			| Self::SelectMergeMode { selection, .. } => Some(selection),
			_ => None,
		}
	}
}

enum Task {
	Discover {
		format: ComponentFormat,
		key: ComponentPath,
	},
	Inspect {
		components: Vec<TemplateComponent>,
		key: ComponentPath,
	},
	Explore {
		component: TemplateComponent,
		subpath: Option<String>,
		key: ComponentPath,
	},
	GetContents(EditTarget),
	EditContents {
		target: EditTarget,
		edit: ComponentEdit,
	},
	RemoveComponent(EditTarget),
	Include {
		component: TemplateComponent,
		template_id: String,
		format: ComponentFormat,
	},
	Copy {
		component: TemplateComponent,
		instance_id: String,
		merge_mode: ComponentMergeMode,
	},
}

type ComponentResult = (ComponentPath, ComponentSet);

#[derive(Clone)]
struct EditTarget {
	component: TemplateComponent,
	subpath: Option<String>,
	name: String,
}

enum EditResult {
	Contents {
		target: EditTarget,
		contents: ComponentContents,
	},
	Saved,
	Removed(Option<Vec<TemplateComponent>>),
}

enum Editor {
	Control(ControlEditor),
	Text(TextArea<'static>),
}

enum EditorAction {
	Pending,
	Cancel,
	Save(ComponentEdit),
}

#[derive(PartialEq)]
enum WorkerState {
	Idle,
	Running,
	Success,
	Error(String),
}

async fn worker_thread(
	mut config: Config,
	paths: Paths,
	mode: BrowseMode,
	state_tx: Sender<WorkerState>,
	mut task_rx: Receiver<Task>,
	results_tx: Sender<ComponentResult>,
	edit_results_tx: Sender<EditResult>,
	mut o: TerminalOutput,
) {
	while let Some(task) = task_rx.recv().await {
		let _ = state_tx.try_send(WorkerState::Running);
		match task {
			Task::Discover { format, key } => {
				let result = match &mode {
					BrowseMode::Instance {
						instance_config,
						instance_dir,
						..
					} => nitrolaunch::template::discover_components(
						&format,
						&key.path,
						instance_dir,
						instance_config,
						&paths,
						&config.plugins,
						&mut o,
					)
					.await
					.map(|components| ComponentSet::Discovered(components.into_iter().collect())),
					BrowseMode::Template { .. } => unreachable!(),
				};
				send_task_result(
					key,
					result,
					ComponentSet::Discovered(Arc::default()),
					&state_tx,
					&results_tx,
				);
			}
			Task::Inspect { components, key } => {
				let result = match &mode {
					BrowseMode::Template { .. } => nitrolaunch::template::inspect_components(
						&components,
						&paths,
						&config.plugins,
						&mut o,
					)
					.await
					.map(|infos| {
						let components = components
							.into_iter()
							.map(|component| {
								let info = infos
									.iter()
									.find(|info| info.path == component.path)
									.cloned()
									.unwrap_or_else(|| ComponentInfo::new(component.path.clone()));
								(component, info)
							})
							.collect();
						ComponentSet::Template(components)
					}),
					BrowseMode::Instance { .. } => unreachable!(),
				};
				send_task_result(
					key,
					result,
					ComponentSet::Template(Arc::default()),
					&state_tx,
					&results_tx,
				);
			}
			Task::Explore {
				component,
				subpath,
				key,
			} => {
				let result = match &mode {
					BrowseMode::Template { .. } => {
						let storage_dir = paths.internal.join("components");
						get_component_contents(
							&component,
							subpath.as_deref(),
							ComponentLocation::Storage,
							&storage_dir,
							&InstanceConfig::default(),
							&paths,
							&config.plugins,
							&mut o,
						)
						.await
						.and_then(|contents| match contents {
							ComponentContents::Explore(components) => {
								Ok(ComponentSet::Explored(components.into()))
							}
							_ => anyhow::bail!("Component contents are not explorable"),
						})
					}
					BrowseMode::Instance { .. } => unreachable!(),
				};
				send_task_result(
					key,
					result,
					ComponentSet::Explored(Arc::default()),
					&state_tx,
					&results_tx,
				);
			}
			Task::GetContents(target) => {
				let result = match &mode {
					BrowseMode::Instance {
						instance_dir,
						instance_config,
						..
					} => {
						get_component_contents(
							&target.component,
							target.subpath.as_deref(),
							ComponentLocation::Instance,
							instance_dir,
							instance_config,
							&paths,
							&config.plugins,
							&mut NoOp,
						)
						.await
					}
					BrowseMode::Template { .. } => {
						let storage_dir = paths.internal.join("components");
						get_component_contents(
							&target.component,
							target.subpath.as_deref(),
							ComponentLocation::Storage,
							&storage_dir,
							&InstanceConfig::default(),
							&paths,
							&config.plugins,
							&mut NoOp,
						)
						.await
					}
				};
				match result {
					Ok(result) => {
						let _ = edit_results_tx.try_send(EditResult::Contents {
							target,
							contents: result,
						});
						let _ = state_tx.try_send(WorkerState::Success);
					}
					Err(error) => {
						let _ = state_tx.try_send(WorkerState::Error(format!("{error:?}")));
					}
				}
			}
			Task::EditContents { target, edit } => {
				let result = match &mode {
					BrowseMode::Instance {
						instance_dir,
						instance_config,
						..
					} => {
						edit_component(
							&target.component,
							target.subpath.as_deref(),
							ComponentLocation::Instance,
							instance_dir,
							edit,
							false,
							instance_config,
							&paths,
							&config.plugins,
							&mut NoOp,
						)
						.await
					}
					BrowseMode::Template { id, .. } => {
						let id = TemplateID::from(id.clone());
						let is_still_used = Template::is_component_used(
							&target.component,
							&config.templates,
							Some(&id),
						);
						let template = config.templates.get_mut(&id);
						match template {
							Some(template) => {
								let _ = template.reload();
								template
									.edit_component(
										&target.component,
										target.subpath.as_deref(),
										edit,
										is_still_used,
										&paths,
										&config.plugins,
										&mut o,
									)
									.await
									.map(Some)
							}
							None => Err(anyhow::anyhow!("Template not found")),
						}
					}
				};
				if let Err(e) = &result {
					let _ = state_tx.try_send(WorkerState::Error(format!("{e:?}")));
				} else {
					let _ = edit_results_tx.try_send(EditResult::Saved);
					let _ = state_tx.try_send(WorkerState::Success);
				}
			}
			Task::RemoveComponent(target) => {
				match remove(&target, &mut config, &mode, &paths, &mut o).await {
					Ok(template_components) => {
						let _ = edit_results_tx.try_send(EditResult::Removed(template_components));
						let _ = state_tx.try_send(WorkerState::Success);
					}
					Err(error) => {
						let _ = state_tx.try_send(WorkerState::Error(format!("{error:?}")));
					}
				}
			}
			Task::Include {
				component,
				template_id,
				format,
			} => {
				let result = match &mode {
					BrowseMode::Instance {
						instance_config,
						instance_dir,
						..
					} => {
						let template = config
							.templates
							.get_mut(&TemplateID::from(template_id))
							.context("Template does not exist");
						match template {
							Ok(template) => {
								template
									.include(
										&component,
										&format,
										instance_dir,
										instance_config,
										&paths,
										&config.plugins,
										&mut o,
									)
									.await
							}
							Err(error) => Err(error),
						}
					}
					BrowseMode::Template { .. } => unreachable!(),
				};
				match result {
					Ok(()) => {
						let _ = state_tx.try_send(WorkerState::Success);
					}
					Err(error) => {
						let _ = state_tx.try_send(WorkerState::Error(format!("{error:?}")));
					}
				}
			}
			Task::Copy {
				mut component,
				instance_id,
				merge_mode,
			} => {
				component.merge_mode = Some(merge_mode);
				let result = match &mode {
					BrowseMode::Instance { id, .. } => {
						let source_id = InstanceID::from(id.clone());
						let dest_id = InstanceID::from(instance_id);
						match (
							config.instances.get(&source_id),
							config.instances.get(&dest_id),
						) {
							(Some(source), Some(dest)) => {
								source
									.copy_components(
										&[component],
										dest,
										&paths,
										&config.plugins,
										&mut o,
									)
									.await
							}
							_ => Err(anyhow::anyhow!(
								"Source or destination instance does not exist"
							)),
						}
					}
					BrowseMode::Template { .. } => unreachable!(),
				};
				match result {
					Ok(()) => {
						let _ = state_tx.try_send(WorkerState::Success);
					}
					Err(error) => {
						let _ = state_tx.try_send(WorkerState::Error(format!("{error:?}")));
					}
				}
			}
		}
	}
}

async fn remove(
	target: &EditTarget,
	config: &mut Config,
	mode: &BrowseMode,
	paths: &Paths,
	o: &mut TerminalOutput,
) -> anyhow::Result<Option<Vec<TemplateComponent>>> {
	match mode {
		BrowseMode::Instance {
			instance_config,
			instance_dir,
			..
		} => {
			let storage_dir = paths.internal.join("components");
			nitrolaunch::template::remove_component(
				&target.component,
				None,
				instance_config,
				&storage_dir,
				instance_dir,
				ComponentLocation::Instance,
				paths,
				&config.plugins,
				o,
			)
			.await
			.map(|()| None)
		}
		BrowseMode::Template { id, .. } => {
			let id = TemplateID::from(id.clone());
			let is_still_used =
				Template::is_component_used(&target.component, &config.templates, Some(&id));
			let template = config
				.templates
				.get_mut(&id)
				.context("Template not found")?;
			template.reload()?;
			if let Some(subpath) = target.subpath.as_deref() {
				template
					.edit_component(
						&target.component,
						Some(subpath),
						ComponentEdit::Remove,
						is_still_used,
						paths,
						&config.plugins,
						o,
					)
					.await?;
			} else {
				template.remove(&target.component)?;
			}
			Ok(Some(template.components().to_vec()))
		}
	}
}

fn send_task_result(
	key: ComponentPath,
	result: anyhow::Result<ComponentSet>,
	empty: ComponentSet,
	state_tx: &Sender<WorkerState>,
	results_tx: &Sender<ComponentResult>,
) {
	match result {
		Ok(components) => {
			let _ = state_tx.try_send(WorkerState::Success);
			let _ = results_tx.try_send((key, components));
		}
		Err(error) => {
			let _ = state_tx.try_send(WorkerState::Error(format!("{error:?}")));
			let _ = results_tx.try_send((key, empty));
		}
	}
}

fn rounded_block<'a>() -> Block<'a> {
	Block::bordered().border_set(symbols::border::ROUNDED)
}
