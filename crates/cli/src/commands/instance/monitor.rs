use std::{
	collections::HashMap,
	time::{Duration, Instant},
};

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use itertools::Itertools;
use nitrolaunch::{
	config::Config,
	instance::{
		operations::{LOCAL_INSTANCE_OUTPUT_UPDATE_RATE, REMOTE_INSTANCE_OUTPUT_UPDATE_RATE},
		tracking::{REMOTE_STATUS_UPDATE_INTERVAL, RunningInstanceEntry, RunningInstanceRegistry},
	},
	io::paths::Paths,
	shared::id::InstanceID,
};
use ratatui::{
	DefaultTerminal, Frame,
	layout::{Constraint, HorizontalAlignment, Layout, Rect},
	style::{Color, Modifier, Style, Stylize},
	symbols,
	text::{Line, Span},
	widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Widget},
};
use ratatui_textarea::TextArea;
use tokio::{
	sync::mpsc::{Receiver, Sender},
	task::JoinHandle,
};

use crate::{commands::CmdData, output::TerminalOutput, prompt::get_key};

const SPINNER_INTERVAL: Duration = Duration::from_millis(300);
const RUNTIME_INTERVAL: Duration = Duration::from_secs(1);
const SPINNER_FRAMES: [&str; 4] = ["⡈", "⠔", "⠢", "⢁"];

pub async fn run(mut data: CmdData<'_>, mode: Mode) -> anyhow::Result<()> {
	data.ensure_config(false).await?;

	let instances: Vec<_> = data
		.config
		.get()
		.instances
		.keys()
		.cloned()
		.sorted()
		.collect();

	let state = State::new(
		mode,
		data.config.take().unwrap(),
		data.paths.clone(),
		instances,
		data.output.logger(),
	)
	.await?;

	ratatui::run(move |terminal| renderer(terminal, state)).context("Failed to run app")
}

#[derive(Clone)]
pub enum Mode {
	Monitor,
	Logs(InstanceID),
}

/// State for the application
struct State<'a> {
	/// Mode for operation
	mode: Mode,
	/// Handles for the output and status workers
	workers: Vec<JoinHandle<()>>,
	/// Sends tasks to the worker thread
	output_tx: Sender<Task>,
	/// Receiver for instance output updates
	output_rx: Receiver<InstanceOutput>,
	/// Receiver for instance status updates
	status_rx: tokio::sync::watch::Receiver<Vec<RunningInstanceEntry>>,
	/// Receiver for instance logs
	logs_rx: Receiver<Vec<String>>,
	/// Available instances
	instances: Vec<InstanceID>,
	/// Output for each instance
	output: HashMap<InstanceID, InstanceOutput>,
	/// The instances that are currently running
	running_instances: Vec<RunningInstanceEntry>,
	/// Logs for the current instance
	logs: Vec<String>,
	/// Current focus state for the app
	focus: FocusState,
	/// Input field to send to instances
	input: TextArea<'a>,
	/// List of instances / logs to display
	list: List<'a>,
	/// State for the instance / log list widget
	list_state: ListState,
	/// Last selected instance
	last_selected_instance: Option<InstanceID>,
	/// Scroll from the bottom of the console. 0 will auto-scroll.
	console_scroll: u64,
	/// Height of the console area for scrolling purposes
	console_scroll_height: u64,
	/// Horizontal scroll from the left of the console
	console_horizontal_scroll: u16,
	/// History of input commands. The last entry is the current input.
	input_history: Vec<String>,
	/// Index of the current input history entry
	input_history_index: usize,
	/// Current filter applied to messages
	filter: Filter,
	/// Current frame for running instance indicators
	spinner_stage: usize,
	/// Time when the running instance indicators last advanced
	last_spinner_update: Instant,
	/// Time when the runtime display last updated
	last_runtime_update: Instant,
	/// Instance we are viewing logs for
	log_instance: Option<InstanceID>,
}

impl<'a> State<'a> {
	/// Initialize state with widgets
	async fn new(
		mode: Mode,
		config: Config,
		paths: Paths,
		instances: Vec<InstanceID>,
		o: TerminalOutput,
	) -> anyhow::Result<Self> {
		let registry = RunningInstanceRegistry::open(&paths)?;
		let running_instances: Vec<RunningInstanceEntry> =
			registry.iter_entries().cloned().collect();

		// Setup workers
		let (output_tx, output_rx) = tokio::sync::mpsc::channel(12);
		let (focus_tx, focus_rx) = tokio::sync::mpsc::channel(12);
		let (status_tx, status_rx) = tokio::sync::watch::channel(running_instances.clone());
		let (logs_tx, logs_rx) = tokio::sync::mpsc::channel(12);
		let status_plugins = config.plugins.clone();
		let mut workers = Vec::new();
		workers.push(tokio::spawn(output_worker(
			config,
			paths.clone(),
			output_tx,
			logs_tx,
			focus_rx,
			o.logger(),
		)));
		if let Mode::Monitor = &mode {
			workers.push(tokio::spawn(status_worker(
				paths.clone(),
				status_plugins,
				status_tx,
				registry,
				o.logger(),
			)));
		}

		// Input bar
		let mut input = TextArea::new(Vec::new());
		input.set_style(Style::new().white());
		let input_block = rounded_block().title("Input");
		input.set_block(input_block);

		// Instance / log list
		let list = List::default()
			.highlight_style(Style::new().green())
			.highlight_symbol(">");
		let mut list_state = ListState::default();
		list_state.select_first();

		let log_instance = match &mode {
			Mode::Logs(instance_id) => Some(instance_id.clone()),
			_ => None,
		};
		let is_log_mode = log_instance.is_some();

		let mut out = Self {
			mode,
			workers,
			status_rx,
			output_tx: focus_tx,
			output_rx,
			logs_rx,
			instances,
			output: HashMap::new(),
			running_instances,
			logs: Vec::new(),
			focus: FocusState::List,
			input,
			list,
			list_state,
			last_selected_instance: None,
			console_scroll: 0,
			console_scroll_height: 0,
			console_horizontal_scroll: 0,
			input_history: vec![String::new()],
			input_history_index: 0,
			filter: Filter::All,
			spinner_stage: 0,
			last_spinner_update: Instant::now(),
			last_runtime_update: Instant::now(),
			log_instance,
		};

		if is_log_mode {
			out.enter_log_mode();
		} else {
			out.select();
		}

		Ok(out)
	}

	fn focus_out(&mut self) {
		match self.focus {
			FocusState::Input => self.focus = FocusState::Console,
			FocusState::Console => self.focus = FocusState::List,
			FocusState::List => {
				if !matches!(self.mode, Mode::Logs(..)) {
					self.exit_log_mode();
				}
			}
		}
	}

	fn get_selected_instance(&self) -> Option<InstanceID> {
		self.list_state
			.selected()
			.and_then(|i| self.instances.get(i))
			.cloned()
	}

	fn get_selected_log(&self) -> Option<String> {
		if self.logs.is_empty() {
			return None;
		}
		self.logs
			.get(self.list_state.selected().unwrap_or(0))
			.cloned()
	}

	fn send_input(&mut self) {
		let text = self.input.lines().join("\n");
		let _ = self.output_tx.try_send(Task::SendInput {
			instance_id: self.get_selected_instance().unwrap_or_default(),
			input: format!("{text}\n"),
		});
		*self.input_history.last_mut().unwrap() = text;
		self.input_history.push(String::new());
		self.input.clear();
		self.input_history_index = self.input_history.len() - 1;
	}

	fn set_input(&mut self, text: String) {
		self.input.clear();
		for c in text.chars() {
			self.input
				.input(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
		}
	}

	/// Selects the currently highlighted instance or log in the list and sets it as the focus
	fn select(&mut self) {
		if let Some(log_instance) = &self.log_instance {
			let Some(selected_log) = self.get_selected_log() else {
				return;
			};

			self.console_scroll = 0;
			self.output.remove(log_instance);

			let after = self
				.output
				.get(log_instance)
				.map(|x| x.output.len() as u64)
				.unwrap_or(0);
			let _ = self.output_tx.try_send(Task::Focus(Focus {
				instance_id: log_instance.clone(),
				after,
				process_id: 0,
				log: Some(selected_log),
			}));
		} else {
			let Some(instance_id) = self.get_selected_instance() else {
				return;
			};

			if Some(instance_id.clone()) == self.last_selected_instance {
				return;
			}
			self.last_selected_instance = Some(instance_id.clone());
			self.console_scroll = 0;

			let (after, process_id) = self
				.output
				.get(&instance_id)
				.map(|x| (x.output.len() as u64, x.process_id))
				.unwrap_or((0, 0));
			let _ = self.output_tx.try_send(Task::Focus(Focus {
				instance_id: instance_id.clone(),
				after,
				process_id,
				log: None,
			}));
		}
	}

	fn set_filter(&mut self, filter: Filter) {
		self.filter = filter;
		self.console_scroll = 0;
	}

	fn enter_log_mode(&mut self) {
		if let Mode::Monitor = &self.mode {
			self.log_instance = self.get_selected_instance();
		}
		if let Some(instance_id) = &self.log_instance {
			self.list_state.select_first();
			let _ = self
				.output_tx
				.try_send(Task::FetchLogs(instance_id.clone()));
		}
	}

	fn exit_log_mode(&mut self) {
		if let Some(log_instance) = &self.log_instance {
			self.output.remove(log_instance);
		}
		let idx = self
			.log_instance
			.as_ref()
			.and_then(|x| self.instances.iter().position(|y| y == x));
		self.log_instance = None;
		self.list_state.select(idx);
		self.select();
	}
}

impl<'a> Drop for State<'a> {
	fn drop(&mut self) {
		for worker in &self.workers {
			worker.abort();
		}
	}
}

/// Main event loop
fn renderer(terminal: &mut DefaultTerminal, mut state: State<'_>) -> anyhow::Result<()> {
	// Initial draw
	terminal.draw(|frame| render(frame, &mut state))?;

	loop {
		let mut should_render = false;
		if state.last_spinner_update.elapsed() >= SPINNER_INTERVAL {
			state.spinner_stage = (state.spinner_stage + 1) % SPINNER_FRAMES.len();
			state.last_spinner_update = Instant::now();
			should_render = true;
		}
		if state.last_runtime_update.elapsed() >= RUNTIME_INTERVAL {
			state.last_runtime_update = Instant::now();
			should_render = true;
		}

		// Check for results or state updates
		if let Ok(output) = state.output_rx.try_recv() {
			let selected_log = state.get_selected_log();
			let entry = state
				.output
				.entry(output.instance_id.clone())
				.or_insert_with(|| InstanceOutput {
					instance_id: output.instance_id.clone(),
					output: String::new(),
					process_id: 0,
					log_id: None,
				});
			if entry.process_id != output.process_id {
				entry.output.clear();
			}

			// Don't append output from old logs
			if state.log_instance.is_some() || selected_log == output.log_id {
				entry.process_id = output.process_id;
				if entry.output.is_empty() {
					entry.output = output.output;
				} else {
					entry.output.push_str(&output.output);
				}
				should_render = true;
			}
		}

		if state.status_rx.has_changed().unwrap_or(false) {
			state.running_instances = state.status_rx.borrow_and_update().clone();
			should_render = true;
		}

		if let Ok(logs) = state.logs_rx.try_recv() {
			state.logs = logs;
			should_render = true;
			if !state.logs.is_empty() {
				state.list_state.select_first();
				state.select();
			}
		}

		// Key checks. If there is no key event, no need to re-render
		let key = get_key()?;
		if let Some(key) = key {
			should_render = true;

			match state.focus {
				_ if key.code == KeyCode::Esc => state.focus_out(),
				_ if key.code == KeyCode::Char('q') && state.focus != FocusState::Input => break,
				FocusState::List => match key.code {
					KeyCode::Up | KeyCode::Char('k') => {
						state.list_state.select_previous();
						state.select();
					}
					KeyCode::Down | KeyCode::Char('j') => {
						state.list_state.select_next();
						state.select();
					}
					KeyCode::Enter | KeyCode::Tab => {
						state.focus = FocusState::Console;
					}
					KeyCode::Char('l') => {
						if state.log_instance.is_none() {
							state.enter_log_mode();
						} else {
							state.focus_out();
						}
					}
					_ => {}
				},
				FocusState::Console => match key.code {
					KeyCode::Tab => state.focus = FocusState::List,
					KeyCode::Enter => state.focus = FocusState::Input,
					KeyCode::Up | KeyCode::Char('k') => {
						if state.console_scroll < state.console_scroll_height {
							state.console_scroll += 1;
						}
					}
					KeyCode::Down | KeyCode::Char('j') => {
						if state.console_scroll > 0 {
							state.console_scroll -= 1;
						}
					}
					KeyCode::Left | KeyCode::Char('h') => {
						if state.console_horizontal_scroll > 0 {
							state.console_horizontal_scroll -= 1;
						}
					}
					KeyCode::Right | KeyCode::Char('l') => {
						state.console_horizontal_scroll += 1;
					}
					KeyCode::Char(' ') => {
						state.console_scroll = 0;
						state.console_horizontal_scroll = 0;
					}
					KeyCode::Char('a') => state.set_filter(Filter::All),
					KeyCode::Char('i') => state.set_filter(Filter::Info),
					KeyCode::Char('w') => state.set_filter(Filter::Warn),
					KeyCode::Char('e') => state.set_filter(Filter::Error),
					KeyCode::Char('c') => state.set_filter(Filter::Chat),
					_ => {}
				},
				FocusState::Input => match key.code {
					KeyCode::Enter => {
						let line = state.input.lines().first().unwrap();
						if !line.is_empty() {
							state.send_input();
						}
					}
					KeyCode::Up => {
						if state.input_history_index > 0 {
							state.input_history_index -= 1;
							state.set_input(state.input_history[state.input_history_index].clone());
						}
					}
					KeyCode::Down => {
						if state.input_history_index < state.input_history.len() - 1 {
							state.input_history_index += 1;
							state.set_input(state.input_history[state.input_history_index].clone());
						}
					}
					_ => {
						state.input.input(key);
						if let Some(last) = state.input_history.last_mut() {
							*last = state.input.lines().join("\n");
						}
					}
				},
			}
		};

		// Re-render
		if should_render {
			terminal.draw(|frame| render(frame, &mut state))?;
		}
	}
	Ok(())
}

/// Main render
fn render<'a>(frame: &mut Frame, state: &mut State<'a>) {
	let layout = Layout::vertical([
		Constraint::Length(1),
		Constraint::Fill(1),
		Constraint::Length(1),
	]);
	let layout = frame.area().layout::<3>(&layout);
	let header_pane = layout[0];
	let main_pane = layout[1];
	let status_pane = layout[2];

	// Draw panes

	// Status bar

	let is_log_mode = matches!(state.mode, Mode::Logs(..));
	let can_unfocus_logs = !is_log_mode && state.log_instance.is_some();
	let keybinds_text = match state.focus {
		FocusState::List => {
			if can_unfocus_logs {
				"q to quit; k/j for up/down; tab/enter to focus console; esc/l to stop viewing logs"
			} else if is_log_mode {
				"q to quit; k/j for up/down; tab/enter to focus console"
			} else {
				"q to quit; k/j for up/down; tab/enter to focus console; l to view logs"
			}
		}
		FocusState::Console => {
			"esc to return to list; h/k/j/l for scroll; enter to focus input; space to jump to bottom; a/i/w/e/c for filter"
		}
		FocusState::Input => "esc to exit search; enter to submit; up/down to navigate history",
	};

	let keybinds = Paragraph::new(keybinds_text);
	frame.render_widget(keybinds, status_pane);

	// Main layout
	let main_layout = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(3)]);
	let main_layout = main_pane.layout::<2>(&main_layout);
	let list_pane = main_layout[0];
	let console_pane = main_layout[1];

	// Instance list
	let title = if let Some(log_instance) = &state.log_instance {
		format!("Logs for {}", log_instance)
	} else {
		"Instances".into()
	};
	let mut block = rounded_block().title(title);
	if state.focus == FocusState::List {
		block = block.border_style(Style::new().green());
	}
	let inner = block.inner(list_pane);
	let item_width = inner.width as usize;
	let items: Vec<_> = if state.log_instance.is_some() {
		state
			.logs
			.iter()
			.map(|x| ListItem::new(x.clone()))
			.collect()
	} else {
		state
			.instances
			.iter()
			.map(|x| {
				let is_running = state
					.running_instances
					.iter()
					.any(|entry| *entry.instance_id == **x);
				let runtime = state
					.running_instances
					.iter()
					.find(|entry| *entry.instance_id == **x)
					.and_then(|entry| entry.runtime());
				let runtime = runtime.map(format_runtime).unwrap_or_default();
				let (indicator, indicator_style) = if is_running {
					(
						format!("{} ", SPINNER_FRAMES[state.spinner_stage]),
						Style::new().yellow(),
					)
				} else {
					("○ ".to_owned(), Style::new().dark_gray())
				};
				let instance_id = x.to_string();
				let padding =
					item_width.saturating_sub(indicator.len() + instance_id.len() + runtime.len());
				ListItem::new(Line::from(vec![
					Span::styled(indicator, indicator_style),
					Span::raw(instance_id),
					Span::raw(" ".repeat(padding)),
					Span::styled(runtime, Style::new().blue()),
				]))
			})
			.collect()
	};
	state.list = state.list.clone().items(items);
	frame.render_widget(block, list_pane);
	frame.render_stateful_widget(&state.list, inner, &mut state.list_state);

	// Console pane
	let mut block = rounded_block().title("Console");
	if state.focus == FocusState::Console {
		block = block.border_style(Style::new().green());
	}
	let inner_area = block.inner(console_pane);
	frame.render_widget(block, console_pane);
	let instance_id = state
		.log_instance
		.clone()
		.or_else(|| state.get_selected_instance());
	if let Some(instance_id) = instance_id {
		let mut scroll_height = 0;
		let widget = ConsoleWidget {
			instance_id,
			state,
			scroll_height: &mut scroll_height,
		};

		frame.render_widget(widget, inner_area);
		state.console_scroll_height = scroll_height;
	} else {
		frame.render_widget(Clear, inner_area);
	};

	// Header pane
	let layout = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]);
	let layout = header_pane.layout::<2>(&layout);
	let left_header_pane = layout[0];
	let filter_pane = layout[1];
	let text = Line::from("Nitrolaunch");
	frame.render_widget(text, left_header_pane);

	let filters = [
		Filter::All,
		Filter::Info,
		Filter::Warn,
		Filter::Error,
		Filter::Chat,
	];
	let filters = filters.iter().map(|x| {
		if state.filter == *x {
			x.to_span().underlined()
		} else {
			x.to_span()
		}
	});
	let text = Line::from(filters.collect::<Vec<_>>()).alignment(HorizontalAlignment::Right);
	frame.render_widget(text, filter_pane);
}

/// Focus state for the TUI
#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusState {
	List,
	Console,
	Input,
}

struct ConsoleWidget<'a, 'b, 'c> {
	instance_id: InstanceID,
	state: &'a mut State<'b>,
	scroll_height: &'c mut u64,
}

impl<'a, 'b, 'c> Widget for ConsoleWidget<'a, 'b, 'c> {
	fn render(self, area: Rect, buf: &mut ratatui::prelude::Buffer) {
		let layout = Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]);
		let layout = area.layout::<2>(&layout);
		let output_pane = layout[0];
		let input_pane = layout[1];

		// Output pane
		let block = Block::new();
		let inner_area = block.inner(output_pane);
		block.render(output_pane, buf);

		// Output
		let default = InstanceOutput {
			instance_id: self.instance_id.clone(),
			output: "Loading...".into(),
			process_id: 0,
			log_id: None,
		};
		let output_text = self.state.output.get(&self.instance_id).unwrap_or(&default);
		let visible_lines = inner_area.height as u64;

		// We do our own scrolling
		let mut scroll_height = 0;
		let mut lines = Vec::new();
		for line in output_text.output.lines().rev() {
			let matches = self.state.filter.check_line(line);
			if !matches {
				continue;
			}
			scroll_height += 1;
			if scroll_height >= self.state.console_scroll
				&& scroll_height < self.state.console_scroll + visible_lines
			{
				let line = format_instance_stdout_line_ratatui(line);
				lines.insert(0, line);
			}
		}
		let scroll_height = scroll_height.saturating_sub(visible_lines);
		*self.scroll_height = scroll_height;

		let output = Paragraph::new(lines).scroll((0, self.state.console_horizontal_scroll));
		output.render(inner_area, buf);

		// Input
		let input_block = self.state.input.block().unwrap();
		let input_block_style = if self.state.focus == FocusState::Input {
			Style::new().green()
		} else {
			Style::new().gray()
		};
		let input_block = input_block.clone().border_style(input_block_style);
		self.state.input.set_block(input_block);
		self.state.input.render(input_pane, buf);
	}
}

/// Formats an output line as ratatui text instead of terminal escape sequences
fn format_instance_stdout_line_ratatui(line: &str) -> Line<'static> {
	if line.starts_with('\u{001b}') {
		return Line::raw(line.to_owned());
	}

	let mut spans = Vec::new();
	let (timestamp, remainder) = if line.starts_with('[') {
		line.find(']')
			.map(|end| (&line[..=end], &line[end + 1..]))
			.unwrap_or(("", line))
	} else {
		("", line)
	};

	if !timestamp.is_empty() {
		spans.push(Span::styled(timestamp.to_owned(), Style::new().dark_gray()));
	}

	let levels = [
		("/INFO", Style::new().dark_gray()),
		("/WARN", Style::new().yellow()),
		("/ERROR", Style::new().red()),
	];
	let Some((level_start, (level, level_style))) = levels
		.iter()
		.filter_map(|level| remainder.find(level.0).map(|start| (start, level)))
		.min_by_key(|(start, _)| *start)
	else {
		spans.extend(format_section_codes(remainder));
		return Line::from(spans);
	};

	spans.push(Span::raw(remainder[..level_start].to_owned()));
	spans.push(Span::styled((*level).to_owned(), *level_style));
	spans.extend(format_section_codes(
		&remainder[level_start + level.len()..],
	));
	Line::from(spans)
}

/// Converts Minecraft section codes in a message into ratatui spans.
fn format_section_codes(text: &str) -> Vec<Span<'static>> {
	let mut spans = Vec::new();
	let mut style = Style::default();
	let mut content = String::new();

	let push_content = |spans: &mut Vec<Span<'static>>, content: &mut String, style: Style| {
		if !content.is_empty() {
			spans.push(Span::styled(std::mem::take(content), style));
		}
	};

	let mut chars = text.chars();
	while let Some(character) = chars.next() {
		if character != '§' {
			content.push(character);
			continue;
		}

		let Some(code) = chars.next() else {
			content.push(character);
			break;
		};

		let Some(new_style) = section_style(code, style) else {
			content.push(character);
			content.push(code);
			continue;
		};

		push_content(&mut spans, &mut content, style);
		style = new_style;
	}

	push_content(&mut spans, &mut content, style);
	spans
}

fn section_style(code: char, current: Style) -> Option<Style> {
	let color = match code.to_ascii_lowercase() {
		'0' => Some(Color::Rgb(0, 0, 0)),
		'1' => Some(Color::Rgb(0, 0, 170)),
		'2' => Some(Color::Rgb(0, 170, 0)),
		'3' => Some(Color::Rgb(0, 170, 170)),
		'4' => Some(Color::Rgb(170, 0, 0)),
		'5' => Some(Color::Rgb(170, 0, 170)),
		'6' => Some(Color::Rgb(255, 170, 0)),
		'7' => Some(Color::Rgb(170, 170, 170)),
		'8' => Some(Color::Rgb(85, 85, 85)),
		'9' => Some(Color::Rgb(85, 85, 255)),
		'a' => Some(Color::Rgb(85, 255, 85)),
		'b' => Some(Color::Rgb(85, 255, 255)),
		'c' => Some(Color::Rgb(255, 85, 85)),
		'd' => Some(Color::Rgb(255, 85, 255)),
		'e' => Some(Color::Rgb(255, 255, 85)),
		'f' => Some(Color::Rgb(255, 255, 255)),
		_ => None,
	};

	if let Some(color) = color {
		return Some(Style::default().fg(color));
	}

	match code.to_ascii_lowercase() {
		'k' => Some(current.add_modifier(Modifier::RAPID_BLINK)),
		'l' => Some(current.add_modifier(Modifier::BOLD)),
		'm' => Some(current.add_modifier(Modifier::CROSSED_OUT)),
		'n' => Some(current.add_modifier(Modifier::UNDERLINED)),
		'o' => Some(current.add_modifier(Modifier::ITALIC)),
		'r' => Some(Style::default()),
		_ => None,
	}
}

/// Worker for fetching instance output and sending input
async fn output_worker(
	config: Config,
	paths: Paths,
	output_tx: Sender<InstanceOutput>,
	logs_tx: Sender<Vec<String>>,
	mut task_rx: Receiver<Task>,
	mut o: TerminalOutput,
) {
	let mut focus = None;
	let mut output_interval = tokio::time::interval(LOCAL_INSTANCE_OUTPUT_UPDATE_RATE);
	loop {
		tokio::select! {
			Some(task) = task_rx.recv() => {
				match task {
					Task::Focus(new_focus) => {
						if let Some(instance) = config.instances.get(&new_focus.instance_id) {
							if instance.config().is_remote {
								output_interval = tokio::time::interval(REMOTE_INSTANCE_OUTPUT_UPDATE_RATE);
							} else {
								output_interval = tokio::time::interval(LOCAL_INSTANCE_OUTPUT_UPDATE_RATE);
							}
						}
						focus = Some(new_focus);
					}
					Task::SendInput { instance_id, input } => {
						if let Some(instance) = config.instances.get(&instance_id) {
							let _ = instance.send_input(&input, None, &paths, &config.plugins, &mut o).await;
						}
					}
					Task::FetchLogs(instance_id) => {
						if let Some(instance) = config.instances.get(&instance_id) {
							let logs = instance.get_logs(&config.plugins, &paths, &mut o).await;
							if let Ok(logs) = logs {
								let _ = logs_tx.try_send(logs.into_iter().rev().collect());
							}
						}
					}
				}
			}
			_ = output_interval.tick() => {
				let Some(focus) = &mut focus else {
					continue;
				};
				let Some(instance) = config.instances.get(&focus.instance_id) else {
					continue;
				};
				if let Some(log_id) = &focus.log {
					if focus.after != 0 {
						continue;
					}

					let log = instance.get_log(log_id, &config.plugins, &paths, &mut o).await;
					let log = log.unwrap_or_else(|_| "Failed to fetch log".into());
					focus.after = log.len() as u64;
					let _ = output_tx.try_send(InstanceOutput {
						instance_id: focus.instance_id.clone(),
						output: log,
						process_id: 0,
						log_id: Some(log_id.clone()),
					});
				} else if let Ok(output) = instance.get_output(focus.after, &paths, &config.plugins, &mut o).await {
					if output.process_id != focus.process_id {
						focus.after = 0;
						focus.process_id = output.process_id;
					}
					focus.after += output.output.len() as u64;
					let _ = output_tx.try_send(InstanceOutput {
						instance_id: focus.instance_id.clone(),
						output: output.output,
						process_id: output.process_id,
						log_id: None,
					});
				}
			}
		}
	}
}

/// Worker for updating the running instance registry
async fn status_worker(
	paths: Paths,
	plugins: nitrolaunch::plugin::PluginManager,
	status_tx: tokio::sync::watch::Sender<Vec<RunningInstanceEntry>>,
	mut registry: RunningInstanceRegistry,
	mut o: TerminalOutput,
) {
	let mut local_status_interval = tokio::time::interval(Duration::from_millis(150));
	let mut remote_status_interval = tokio::time::interval(REMOTE_STATUS_UPDATE_INTERVAL);
	loop {
		tokio::select! {
			_ = local_status_interval.tick() => {
				let _ = registry.reread();
				let _ = registry.update_from_plugins(false, &plugins, &paths, &mut o).await;
				status_tx.send_replace(registry.iter_entries().cloned().collect());
				let _ = registry.write();
			}
			_ = remote_status_interval.tick() => {
				let _ = registry.reread();
				let _ = registry.update_from_plugins(true, &plugins, &paths, &mut o).await;
				status_tx.send_replace(registry.iter_entries().cloned().collect());
				let _ = registry.write();
			}
		}
	}
}

/// Task for the worker to work on
enum Task {
	Focus(Focus),
	SendInput {
		instance_id: InstanceID,
		input: String,
	},
	FetchLogs(InstanceID),
}

struct Focus {
	instance_id: InstanceID,
	after: u64,
	process_id: u32,
	log: Option<String>,
}

/// Update for output received from an instance
struct InstanceOutput {
	instance_id: InstanceID,
	output: String,
	process_id: u32,
	log_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
	All,
	Info,
	Warn,
	Error,
	Chat,
}

impl Filter {
	fn style(&self) -> Style {
		match self {
			Filter::All => Style::new().white(),
			Filter::Info => Style::new().gray(),
			Filter::Warn => Style::new().yellow(),
			Filter::Error => Style::new().red(),
			Filter::Chat => Style::new().blue(),
		}
	}

	fn to_span(&self) -> Span<'static> {
		let text = match self {
			Filter::All => "all ",
			Filter::Info => "info ",
			Filter::Warn => "warn ",
			Filter::Error => "error ",
			Filter::Chat => "chat ",
		};
		Span::raw(text).style(self.style())
	}

	fn check_line(&self, line: &str) -> bool {
		match self {
			Filter::All => true,
			Filter::Info => line.contains("INFO"),
			Filter::Warn => line.contains("WARN"),
			Filter::Error => line.contains("ERR"),
			Filter::Chat => line.contains("CHAT"),
		}
	}
}

fn rounded_block<'a>() -> Block<'a> {
	Block::bordered().border_set(symbols::border::ROUNDED)
}

fn format_runtime(duration: Duration) -> String {
	let total_seconds = duration.as_secs();
	let hours = total_seconds / 3600;
	let minutes = (total_seconds % 3600) / 60;
	let seconds = total_seconds % 60;
	format!("{:02}h {:02}m {:02}s", hours, minutes, seconds)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn section_colors_use_exact_minecraft_rgb_values() {
		let palette = [
			('0', Color::Rgb(0, 0, 0)),
			('1', Color::Rgb(0, 0, 170)),
			('2', Color::Rgb(0, 170, 0)),
			('3', Color::Rgb(0, 170, 170)),
			('4', Color::Rgb(170, 0, 0)),
			('5', Color::Rgb(170, 0, 170)),
			('6', Color::Rgb(255, 170, 0)),
			('7', Color::Rgb(170, 170, 170)),
			('8', Color::Rgb(85, 85, 85)),
			('9', Color::Rgb(85, 85, 255)),
			('a', Color::Rgb(85, 255, 85)),
			('b', Color::Rgb(85, 255, 255)),
			('c', Color::Rgb(255, 85, 85)),
			('d', Color::Rgb(255, 85, 255)),
			('e', Color::Rgb(255, 255, 85)),
			('f', Color::Rgb(255, 255, 255)),
		];

		for (code, expected) in palette {
			assert_eq!(
				section_style(code, Style::default()).unwrap().fg,
				Some(expected)
			);
			assert_eq!(
				section_style(code.to_ascii_uppercase(), Style::default())
					.unwrap()
					.fg,
				Some(expected)
			);
		}
	}
}
