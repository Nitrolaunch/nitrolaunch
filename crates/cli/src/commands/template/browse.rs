use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::Context;
use crossterm::event::KeyCode;
use nitrolaunch::{
	config_crate::instance::InstanceConfig,
	instance_crate::template::{
		BUILTIN_FILE_FORMAT, BUILTIN_JSON_FORMAT, ComponentFormat, DiscoveredComponent,
	},
	plugin_crate::hook::hooks::AddComponentFormats,
	shared::output::NoOp,
};
use ratatui::{
	DefaultTerminal, Frame,
	layout::{Constraint, Layout},
	style::Style,
	text::{Line, Span},
	widgets::{Block, List, ListItem, ListState, Paragraph},
};
use tokio::{
	sync::mpsc::{Receiver, Sender},
	task::JoinHandle,
};

use crate::{
	commands::CmdData,
	output::{fit_message_width, nitro_icon_to_unicode},
	prompt::{get_key, pick_instance},
};

pub async fn run(data: &mut CmdData<'_>, instance: Option<String>) -> anyhow::Result<()> {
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

	let mut formats = vec![
		(*BUILTIN_FILE_FORMAT).clone(),
		(*BUILTIN_JSON_FORMAT).clone(),
	];
	let plugins = data.config.get().plugins.clone();
	let plugin_formats = data
		.config
		.get_mut()
		.plugins
		.call_hook(AddComponentFormats, &(), &data.paths, &mut NoOp)
		.await?
		.flatten_all_results(&mut NoOp)
		.await?;
	formats.extend(plugin_formats);
	formats.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

	let state = State::new(
		plugins,
		data.paths.clone(),
		instance_config,
		instance_dir,
		formats,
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

struct State {
	worker: JoinHandle<()>,
	worker_state: WorkerState,
	worker_state_rx: Receiver<WorkerState>,
	task_tx: Sender<Task>,
	results_rx: Receiver<ComponentResult>,
	formats: Vec<ComponentFormat>,
	format_list_state: ListState,
	component_list_state: ListState,
	focus: Focus,
	path: String,
	components: Vec<DiscoveredComponent>,
	cache: HashMap<ComponentPath, Arc<Vec<DiscoveredComponent>>>,
	loading_path: Option<ComponentPath>,
}

impl State {
	fn new(
		plugins: nitrolaunch::plugin::PluginManager,
		paths: nitrolaunch::io::paths::Paths,
		instance_config: InstanceConfig,
		instance_dir: PathBuf,
		formats: Vec<ComponentFormat>,
	) -> Self {
		let (state_tx, worker_state_rx) = tokio::sync::mpsc::channel(4);
		let (task_tx, task_rx) = tokio::sync::mpsc::channel(4);
		let (results_tx, results_rx) = tokio::sync::mpsc::channel(4);
		let worker = tokio::spawn(worker_thread(
			plugins,
			paths,
			instance_config,
			instance_dir,
			state_tx,
			task_rx,
			results_tx,
		));

		let mut format_list_state = ListState::default();
		format_list_state.select_first();
		let mut component_list_state = ListState::default();
		component_list_state.select_first();

		let mut state = Self {
			worker,
			worker_state: WorkerState::Idle,
			worker_state_rx,
			task_tx,
			results_rx,
			formats,
			format_list_state,
			component_list_state,
			focus: Focus::Components,
			path: String::new(),
			components: Vec::new(),
			cache: HashMap::new(),
			loading_path: None,
		};
		state.fetch_components();
		state
	}

	fn selected_format(&self) -> Option<&ComponentFormat> {
		self.format_list_state
			.selected()
			.and_then(|selected| self.formats.get(selected))
	}

	fn current_key(&self) -> Option<ComponentPath> {
		self.selected_format()
			.map(|format| ComponentPath::for_format(format, self.path.clone()))
	}

	fn fetch_components(&mut self) {
		let Some(format) = self.selected_format().cloned() else {
			self.components.clear();
			return;
		};
		let key = ComponentPath::for_format(&format, self.path.clone());
		if let Some(components) = self.cache.get(&key) {
			self.components = (**components).clone();
			self.loading_path = None;
			self.component_list_state.select_first();
			return;
		}

		self.components.clear();
		self.loading_path = Some(key.clone());
		let _ = self.task_tx.try_send(Task { format, key });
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
			self.fetch_components();
		}
	}

	fn enter_selected_component(&mut self) {
		let Some(index) = self.component_list_state.selected() else {
			return;
		};
		let Some(component) = self.components.get(index) else {
			return;
		};
		if component.has_children {
			self.path = component.path.clone();
			self.component_list_state.select_first();
			self.fetch_components();
		}
	}

	fn navigate_parent(&mut self) {
		let Some(parent) = parent_component_path(&self.path) else {
			return;
		};
		self.path = parent;
		self.component_list_state.select_first();
		self.fetch_components();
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
			state.worker_state = worker_state;
			should_render = true;
		}
		if let Ok((key, result)) = state.results_rx.try_recv() {
			if state.loading_path.as_ref() == Some(&key) {
				state.loading_path = None;
			}
			match result {
				Ok(components) => {
					let components = Arc::new(components);
					state.cache.insert(key.clone(), components.clone());
					if state.current_key().as_ref() == Some(&key) {
						state.components = (*components).clone();
						state.component_list_state.select_first();
					}
				}
				Err(error) => {
					if state.current_key().as_ref() == Some(&key) {
						state.components.clear();
						state.worker_state = WorkerState::Error(error);
					}
				}
			}
			should_render = true;
		}

		if let Some(key) = get_key()? {
			should_render = true;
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
				KeyCode::Left => {
					if state.focus == Focus::Components {
						state.navigate_parent()
					}
				}
				KeyCode::Right => {
					if state.focus == Focus::Components {
						state.enter_selected_component()
					}
				}
				KeyCode::Enter => match state.focus {
					Focus::Formats => state.focus = Focus::Components,
					Focus::Components => state.enter_selected_component(),
				},
				KeyCode::Backspace => state.navigate_parent(),
				KeyCode::Esc => match state.focus {
					Focus::Components if !state.path.is_empty() => state.navigate_parent(),
					Focus::Components => state.focus = Focus::Formats,
					Focus::Formats => break,
				},
				_ => {}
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
		let icon = format.icon.map(nitro_icon_to_unicode).unwrap_or("◇");
		let label = if let Some(plugin) = &format.plugin {
			format!("{} ({plugin})", format.name)
		} else {
			format.name.clone()
		};
		ListItem::new(Line::from(vec![
			Span::raw(format!("{icon} ")),
			Span::raw(label),
		]))
	});
	let formats = List::default()
		.items(format_items)
		.highlight_symbol("> ")
		.highlight_style(Style::new().green());
	frame.render_stateful_widget(formats, formats_inner, &mut state.format_list_state);

	let path = if state.path.is_empty() {
		"/"
	} else {
		&state.path
	};
	let components_title = format!("Components in {path}");
	let components_block = browser_block(&components_title, state.focus == Focus::Components);
	let components_inner = components_block.inner(components_area);
	frame.render_widget(components_block, components_area);
	if state.loading_path.is_some() {
		frame.render_widget(
			Paragraph::new("Loading components…").centered(),
			components_inner,
		);
	} else if state.components.is_empty() {
		frame.render_widget(
			Paragraph::new("No components found at this path").centered(),
			components_inner,
		);
	} else {
		let items = component_items(&state.components, components_inner.width);
		let components = List::default()
			.items(items)
			.highlight_symbol("> ")
			.highlight_style(Style::new().green());
		frame.render_stateful_widget(
			components,
			components_inner,
			&mut state.component_list_state,
		);
	}

	let hint = match state.focus {
		Focus::Formats => "k/j select format; tab/right enter components; esc back; q quit",
		Focus::Components => "k/j navigate; enter open; backspace parent; tab/left formats; q quit",
	};
	let worker_status = match &state.worker_state {
		WorkerState::Idle => "Idle".to_string(),
		WorkerState::Running => "Loading...".to_string(),
		WorkerState::Success => "Ready".to_string(),
		WorkerState::Error(error) => error.clone(),
	};
	let status_layout = Layout::horizontal([Constraint::Fill(3), Constraint::Fill(1)]);
	let [hint_area, worker_area] = status_area.layout(&status_layout);
	frame.render_widget(Paragraph::new(hint), hint_area);
	frame.render_widget(
		Paragraph::new(worker_status).style(Style::new().gray()),
		worker_area,
	);
}

fn browser_block<'a>(title: &'a str, focused: bool) -> Block<'a> {
	let block = Block::bordered().title(title);
	if focused {
		block.border_style(Style::new().green())
	} else {
		block.border_style(Style::new().gray())
	}
}

fn component_items(components: &[DiscoveredComponent], width: u16) -> Vec<ListItem<'static>> {
	let width = width as usize;
	let mut items = Vec::with_capacity(components.len());
	for component in components {
		let icon = component
			.icon
			.map(nitro_icon_to_unicode)
			.unwrap_or(if component.has_children { "▸" } else { "·" });
		let name = component.name.as_deref().unwrap_or(&component.path);
		let preview = component.preview.as_deref().unwrap_or("");
		let preview_width = preview.chars().count().min(24).min(width / 3);
		let name_width = width.saturating_sub(icon.chars().count() + preview_width + 4);
		let name = fit_message_width(name, name_width).into_owned();
		let preview = fit_message_width(preview, preview_width).into_owned();
		let line = Line::from(vec![
			Span::raw(format!("{icon} {name} ")),
			Span::styled(preview, Style::new().gray()),
		]);
		items.push(ListItem::new(line));
	}
	items
}

struct Task {
	format: ComponentFormat,
	key: ComponentPath,
}

type ComponentResult = (ComponentPath, Result<Vec<DiscoveredComponent>, String>);

enum WorkerState {
	Idle,
	Running,
	Success,
	Error(String),
}

async fn worker_thread(
	plugins: nitrolaunch::plugin::PluginManager,
	paths: nitrolaunch::io::paths::Paths,
	instance_config: InstanceConfig,
	instance_dir: PathBuf,
	state_tx: Sender<WorkerState>,
	mut task_rx: Receiver<Task>,
	results_tx: Sender<ComponentResult>,
) {
	while let Some(Task { format, key }) = task_rx.recv().await {
		let _ = state_tx.try_send(WorkerState::Running);
		let result = nitrolaunch::template::discover_components(
			&format,
			&key.path,
			&instance_dir,
			&instance_config,
			&paths,
			&plugins,
			&mut NoOp,
		)
		.await;
		let result = match result {
			Ok(components) => {
				let _ = state_tx.try_send(WorkerState::Success);
				Ok(components)
			}
			Err(error) => {
				let error = error.to_string();
				let _ = state_tx.try_send(WorkerState::Error(error.clone()));
				Err(error)
			}
		};
		if results_tx.send((key, result)).await.is_err() {
			break;
		}
	}
}
