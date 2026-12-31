use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nitrolaunch::shared::{
	NitroIcon, SubstringExt,
	control::{Control, ControlSchema, ControlledConfig, Variant},
	keybinds::Keybind,
};
use ratatui::{
	Frame,
	layout::{Constraint, Layout, Rect},
	style::{
		Color::{DarkGray, Green, LightBlue, Red},
		Style,
	},
	text::{Line, Span},
	widgets::{Block, Clear, List, ListItem, ListState, Paragraph},
};
use ratatui_textarea::TextArea;
use serde_json::{Value, from_value, to_value};

use crate::output::icon;

/// Renders a control in the given area of the frame. Area should be 1 row high.
pub fn render_control(
	control: &Control,
	config: &ControlledConfig,
	parent_config: Option<&ControlledConfig>,
	frame: &mut Frame<'_>,
	area: Rect,
) {
	let [title_area, value_area] = area.layout(&Layout::horizontal([
		Constraint::Fill(1),
		Constraint::Fill(1),
	]));

	let ico = control.icon.unwrap_or(NitroIcon::Box);
	let title = format!("{}{}", icon(ico), control.name);
	let title = Span::styled(title, Style::default().bold());
	frame.render_widget(title, title_area);

	let value = config.get(&control.id);
	let derived_value = parent_config.and_then(|parent| parent.get(&control.id));
	let is_derived = value.is_none() && derived_value.is_some();
	let value = value.or(derived_value);

	let value = match value {
		Some(v) => match &control.schema {
			ControlSchema::Boolean => {
				let (ico, color) = if v.as_bool().unwrap_or(false) {
					(NitroIcon::Check, Green)
				} else {
					(NitroIcon::Cross, Red)
				};
				Line::from_iter([
					Span::from("["),
					Span::styled(icon(ico), Style::default().fg(color)),
					Span::from("]"),
				])
			}
			ControlSchema::String { .. } => v
				.as_str()
				.unwrap_or_default()
				.substring_ellipsis(0..16)
				.into(),
			_ => Line::from(v.to_string()),
		},
		None => Span::styled("<unset>", Style::default().fg(DarkGray)).into(),
	};
	let value = value.right_aligned();
	if is_derived {
		let [value_area, inherited_area] = value_area.layout(&Layout::horizontal([
			Constraint::Fill(1),
			Constraint::Length(4),
		]));
		frame.render_widget(
			Span::styled(" [I]", Style::default().fg(LightBlue)),
			inherited_area,
		);
		frame.render_widget(value, value_area);
	} else {
		frame.render_widget(value, value_area);
	}
}

/// Renders a navigable, single-row-per-control list using each control's default value.
pub fn render_control_list(
	controls: &[Control],
	state: &mut ListState,
	frame: &mut Frame<'_>,
	area: Rect,
) {
	let visible_rows = area.height as usize;
	if visible_rows > 0 {
		let selected = state.selected().filter(|index| *index < controls.len());
		let max_offset = controls.len().saturating_sub(visible_rows);
		let offset = state.offset_mut();
		*offset = (*offset).min(max_offset);
		if let Some(selected) = selected {
			if selected < *offset {
				*offset = selected;
			} else if selected - *offset >= visible_rows {
				*offset = selected.saturating_add(1).saturating_sub(visible_rows);
			}
		}
	}

	let mut config = ControlledConfig::default();
	for control in controls {
		if let Some(default) = &control.default {
			config.set(&control.id, default.clone());
		}
	}

	let offset = state.offset();
	for (row, control) in controls.iter().enumerate().skip(offset).take(visible_rows) {
		let row_area = Rect::new(
			area.x,
			area.y.saturating_add((row - offset) as u16),
			area.width,
			1,
		);
		let selected = state.selected() == Some(row);
		let highlight_style = Style::default().fg(Green).bold();
		if selected {
			frame.render_widget(
				Paragraph::new(Line::default()).style(highlight_style),
				row_area,
			);
		}

		let marker_width = area.width.min(2);
		let marker_area = Rect::new(row_area.x, row_area.y, marker_width, 1);
		let marker = if selected { "> " } else { "  " };
		frame.render_widget(
			Span::styled(
				marker,
				if selected {
					highlight_style
				} else {
					Style::default()
				},
			),
			marker_area,
		);

		let control_area = Rect::new(
			row_area.x.saturating_add(marker_width),
			row_area.y,
			area.width.saturating_sub(marker_width),
			1,
		);
		render_control(control, &config, None, frame, control_area);
	}
}

/// Result of handling an input event in a control editor.
#[derive(Debug, PartialEq)]
pub enum ControlEditorEvent {
	Pending,
	Cancel,
	Save(Value),
}

/// State and popup UI for editing one control.
pub struct ControlEditor {
	pub control: Control,
	value: Value,
	state: EditorState,
	error: Option<String>,
}

enum EditorState {
	Boolean,
	Text(TextArea<'static>),
	Keybind(Keybind),
	Choice {
		selected: usize,
		checked: Vec<bool>,
		multiple: bool,
	},
	Slider {
		value: f64,
		min: f64,
		max: f64,
		step: f64,
	},
}

impl ControlEditor {
	/// Creates an editor using the current value, or the control default when unset.
	pub fn new(control: Control, value: Option<Value>) -> anyhow::Result<Self> {
		let value = value
			.or_else(|| control.default.clone())
			.unwrap_or(Value::Null);
		let state = match &control.schema {
			ControlSchema::Boolean => EditorState::Boolean,
			ControlSchema::Choice {
				variants, multiple, ..
			} => {
				let checked = variants
					.iter()
					.map(|variant| {
						if *multiple {
							value.as_array().is_some_and(|values| {
								values
									.iter()
									.any(|value| choice_value_matches(value, variant, true))
							})
						} else {
							choice_value_matches(&value, variant, false)
						}
					})
					.collect::<Vec<_>>();
				let selected = checked.iter().position(|selected| *selected).unwrap_or(0);
				EditorState::Choice {
					selected,
					checked,
					multiple: *multiple,
				}
			}
			ControlSchema::Number {
				min: Some(min),
				max: Some(max),
				step,
				slider: true,
			} => {
				if min > max || *step <= 0.0 {
					anyhow::bail!(
						"Number slider for '{}' requires min <= max and a positive step",
						control.name
					);
				}
				let min = *min as f64;
				let max = *max as f64;
				let step = *step as f64;
				let value = value.as_f64().unwrap_or(min).clamp(min, max);
				let value = slider_step_value(value, min, max, step);
				EditorState::Slider {
					value,
					min,
					max,
					step,
				}
			}
			ControlSchema::String { .. }
			| ControlSchema::Path { .. }
			| ControlSchema::Number { .. }
			| ControlSchema::StringList
			| ControlSchema::Json
			| ControlSchema::List { .. } => {
				let text = editor_text(&control.schema, &value);
				EditorState::Text(TextArea::new(text.lines().map(str::to_owned).collect()))
			}
			ControlSchema::Keybind => EditorState::Keybind(if value.is_null() {
				Keybind::Unbound
			} else {
				from_value(value.clone()).context("Invalid keybind value")?
			}),
			ControlSchema::CopyButton { .. } | ControlSchema::Section => {
				anyhow::bail!("Control '{}' cannot be edited", control.name);
			}
		};

		Ok(Self {
			control,
			value,
			state,
			error: None,
		})
	}

	/// Renders the editor in a centered popup within the supplied window area.
	pub fn render(&self, frame: &mut Frame<'_>, area: Rect) {
		let popup_area = self.popup_area(area);
		frame.render_widget(Clear, popup_area);

		let block = Block::bordered().title(self.control.name.as_str());
		let content_area = block.inner(popup_area);
		frame.render_widget(block, popup_area);

		let [editor_area, status_area] = content_area.layout(&Layout::vertical([
			Constraint::Min(1),
			Constraint::Length(1),
		]));
		match &self.state {
			EditorState::Boolean => {
				let enabled = self.value.as_bool().unwrap_or(false);
				let state = if enabled { "[x] True" } else { "[ ] False" };
				frame.render_widget(Paragraph::new(state).centered(), editor_area);
			}
			EditorState::Text(text) => frame.render_widget(text, editor_area),
			EditorState::Keybind(keybind) => frame.render_widget(
				Paragraph::new(format!("{keybind:?}")).centered(),
				editor_area,
			),
			EditorState::Choice {
				selected, checked, ..
			} => {
				if let ControlSchema::Choice { variants, .. } = &self.control.schema {
					let items = variants.iter().enumerate().map(|(index, variant)| {
						let marker = if checked.get(index).copied().unwrap_or(false) {
							"[x]"
						} else {
							"[ ]"
						};
						ListItem::new(format!("{marker} {}", variant.name))
					});
					let list = List::new(items)
						.highlight_symbol("> ")
						.highlight_style(Style::default().bold().fg(Green));
					let mut list_state = ListState::default();
					if !variants.is_empty() {
						list_state.select(Some(*selected));
					}
					frame.render_stateful_widget(list, editor_area, &mut list_state);
				}
			}
			EditorState::Slider {
				value,
				min,
				max,
				step,
			} => {
				let track = slider_track(editor_area.width, *value, *min, *max);
				let lines = vec![
					Line::from(format!(
						"Value: {}",
						format_slider_number(*value, *min, *max, *step)
					))
					.centered(),
					Line::from(track).centered(),
					Line::from(format!(
						"{} .. {}",
						format_slider_number(*min, *min, *max, *step),
						format_slider_number(*max, *min, *max, *step)
					))
					.centered(),
				];
				frame.render_widget(Paragraph::new(lines).centered(), editor_area);
			}
		}

		let hint = self.hint();
		frame.render_widget(Paragraph::new(Line::from(hint)), status_area);
	}

	/// Handles one key event. Text editors use Ctrl+Enter to apply, preserving Enter for newlines.
	pub fn handle_key(&mut self, input: KeyEvent) -> ControlEditorEvent {
		if input.code == KeyCode::Esc {
			return ControlEditorEvent::Cancel;
		}
		self.error = None;

		match &mut self.state {
			EditorState::Boolean => match input.code {
				KeyCode::Char(' ') => {
					self.value = Value::Bool(!self.value.as_bool().unwrap_or(false));
					ControlEditorEvent::Pending
				}
				KeyCode::Enter => ControlEditorEvent::Save(self.value.clone()),
				_ => ControlEditorEvent::Pending,
			},
			EditorState::Text(text) => {
				if input.code == KeyCode::Enter && input.modifiers.contains(KeyModifiers::CONTROL) {
					let raw = text.lines().join("\n");
					match parse_editor_value(&self.control, &raw) {
						Ok(value) => ControlEditorEvent::Save(value),
						Err(error) => {
							self.error = Some(error);
							ControlEditorEvent::Pending
						}
					}
				} else {
					text.input(input);
					ControlEditorEvent::Pending
				}
			}
			EditorState::Keybind(keybind) => {
				if input.code == KeyCode::Enter && input.modifiers.contains(KeyModifiers::CONTROL) {
					match to_value(*keybind) {
						Ok(value) => ControlEditorEvent::Save(value),
						Err(error) => {
							self.error = Some(format!("Failed to encode keybind: {error}"));
							ControlEditorEvent::Pending
						}
					}
				} else if input
					.modifiers
					.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
				{
					self.error = Some("Keybinds do not support modifier combinations".to_string());
					ControlEditorEvent::Pending
				} else if let Some(pressed) = keybind_from_key(input.code) {
					*keybind = pressed;
					ControlEditorEvent::Pending
				} else {
					ControlEditorEvent::Pending
				}
			}
			EditorState::Choice {
				selected,
				checked,
				multiple,
			} => {
				let variant_count = checked.len();
				match input.code {
					KeyCode::Up | KeyCode::Char('k') if variant_count > 0 => {
						*selected = selected.saturating_sub(1);
					}
					KeyCode::Down | KeyCode::Char('j') if variant_count > 0 => {
						*selected = (*selected + 1).min(variant_count - 1);
					}
					KeyCode::Char(' ') if variant_count > 0 => {
						if *multiple {
							checked[*selected] = !checked[*selected];
						} else {
							checked.fill(false);
							checked[*selected] = true;
						}
					}
					KeyCode::Enter => {
						return ControlEditorEvent::Save(choice_value(&self.control, checked));
					}
					_ => {}
				}
				ControlEditorEvent::Pending
			}
			EditorState::Slider {
				value,
				min,
				max,
				step,
			} => match input.code {
				KeyCode::Left | KeyCode::Char('h') => {
					*value = round_slider_value((*value - *step).max(*min), *min, *max, *step);
					ControlEditorEvent::Pending
				}
				KeyCode::Right | KeyCode::Char('l') => {
					*value = round_slider_value((*value + *step).min(*max), *min, *max, *step);
					ControlEditorEvent::Pending
				}
				KeyCode::Home => {
					*value = round_slider_value(*min, *min, *max, *step);
					ControlEditorEvent::Pending
				}
				KeyCode::End => {
					*value = round_slider_value(*max, *min, *max, *step);
					ControlEditorEvent::Pending
				}
				KeyCode::Enter => match slider_number_value(*value, *step) {
					Ok(value) => ControlEditorEvent::Save(value),
					Err(error) => {
						self.error = Some(error);
						ControlEditorEvent::Pending
					}
				},
				_ => ControlEditorEvent::Pending,
			},
		}
	}

	fn popup_area(&self, area: Rect) -> Rect {
		let name_width = self.control.name.chars().count().saturating_add(4);
		let (content_width, height) = match &self.state {
			EditorState::Boolean | EditorState::Keybind(_) | EditorState::Slider { .. } => (40, 7),
			EditorState::Text(_) => (58, 9),
			EditorState::Choice { .. } => {
				let (variant_width, variant_count) = match &self.control.schema {
					ControlSchema::Choice { variants, .. } => (
						variants
							.iter()
							.map(|variant| variant.name.chars().count().saturating_add(7))
							.max()
							.unwrap_or(20),
						variants.len(),
					),
					_ => (20, 0),
				};
				(
					variant_width,
					variant_count.min(12).saturating_add(4).max(6),
				)
			}
		};
		let hint_width = self.hint().width();
		let width = content_width
			.max(name_width)
			.max(hint_width + 2)
			.clamp(30, 72)
			.min(area.width as usize) as u16;
		let height = (height as u16).min(area.height);
		Rect::new(
			area.x + area.width.saturating_sub(width) / 2,
			area.y + area.height.saturating_sub(height) / 2,
			width,
			height,
		)
	}

	fn hint(&self) -> Span<'static> {
		match self.error.as_deref() {
			Some(error) => Span::styled(error.to_string(), Style::default().fg(Red)),
			None => match self.state {
				EditorState::Boolean => {
					Span::from("space to toggle; enter to apply; esc to cancel")
				}
				EditorState::Choice { multiple: true, .. } => {
					Span::from("up/down to move; space to toggle; enter to apply; esc to cancel")
				}
				EditorState::Choice {
					multiple: false, ..
				} => Span::from("up/down to choose; space to select; enter to apply; esc to cancel"),
				EditorState::Text(_) => Span::from("ctrl+enter to apply; esc to cancel"),
				EditorState::Keybind(_) => {
					Span::from("press a key to bind; ctrl+enter to apply; esc to cancel")
				}
				EditorState::Slider { .. } => Span::from(
					"left/right to adjust; home/end to min/max; enter to apply; esc to cancel",
				),
			},
		}
	}
}

fn slider_step_value(value: f64, min: f64, max: f64, step: f64) -> f64 {
	if value >= max {
		return round_slider_value(max, min, max, step);
	}
	let steps = ((value - min) / step).round();
	round_slider_value((min + steps * step).clamp(min, max), min, max, step)
}

fn round_slider_value(value: f64, min: f64, max: f64, step: f64) -> f64 {
	let precision = decimal_places(min as f32)
		.max(decimal_places(max as f32))
		.max(decimal_places(step as f32))
		.min(45) as i32;
	let factor = 10_f64.powi(precision);
	(value * factor).round() / factor
}

fn format_slider_number(value: f64, min: f64, max: f64, step: f64) -> String {
	let precision = decimal_places(min as f32)
		.max(decimal_places(max as f32))
		.max(decimal_places(step as f32))
		.min(45);
	let value = format!("{value:.precision$}");
	if precision == 0 {
		value
	} else {
		value
			.trim_end_matches('0')
			.trim_end_matches('.')
			.to_string()
	}
}

fn slider_number_value(value: f64, step: f64) -> Result<Value, String> {
	if step == 1.0 {
		value
			.to_string()
			.parse::<i64>()
			.map(|value| Value::Number(value.into()))
			.map_err(|_| "Enter a whole number".to_string())
	} else {
		serde_json::Number::from_f64(value)
			.map(Value::Number)
			.ok_or_else(|| "Enter a finite number".to_string())
	}
}

fn decimal_places(value: f32) -> usize {
	value
		.to_string()
		.split_once('.')
		.map_or(0, |(_, decimal)| decimal.len())
}

fn slider_track(width: u16, value: f64, min: f64, max: f64) -> String {
	let track_width = (width as usize).saturating_sub(2).clamp(1, 60);
	let position = if max > min {
		(((value - min) / (max - min)).clamp(0.0, 1.0) * (track_width - 1) as f64).round() as usize
	} else {
		0
	};
	let mut track = String::with_capacity(track_width + 2);
	track.push('[');
	for index in 0..track_width {
		track.push(if index == position {
			'O'
		} else if index < position {
			'='
		} else {
			'-'
		});
	}
	track.push(']');
	track
}

fn keybind_from_key(code: KeyCode) -> Option<Keybind> {
	match code {
		KeyCode::Char(character) => match character.to_ascii_lowercase() {
			'0' => Some(Keybind::Num0),
			'1' => Some(Keybind::Num1),
			'2' => Some(Keybind::Num2),
			'3' => Some(Keybind::Num3),
			'4' => Some(Keybind::Num4),
			'5' => Some(Keybind::Num5),
			'6' => Some(Keybind::Num6),
			'7' => Some(Keybind::Num7),
			'8' => Some(Keybind::Num8),
			'9' => Some(Keybind::Num9),
			'a' => Some(Keybind::A),
			'b' => Some(Keybind::B),
			'c' => Some(Keybind::C),
			'd' => Some(Keybind::D),
			'e' => Some(Keybind::E),
			'f' => Some(Keybind::F),
			'g' => Some(Keybind::G),
			'h' => Some(Keybind::H),
			'i' => Some(Keybind::I),
			'j' => Some(Keybind::J),
			'k' => Some(Keybind::K),
			'l' => Some(Keybind::L),
			'm' => Some(Keybind::M),
			'n' => Some(Keybind::N),
			'o' => Some(Keybind::O),
			'p' => Some(Keybind::P),
			'q' => Some(Keybind::Q),
			'r' => Some(Keybind::R),
			's' => Some(Keybind::S),
			't' => Some(Keybind::T),
			'u' => Some(Keybind::U),
			'v' => Some(Keybind::V),
			'w' => Some(Keybind::W),
			'x' => Some(Keybind::X),
			'y' => Some(Keybind::Y),
			'z' => Some(Keybind::Z),
			'\'' => Some(Keybind::Apostrophe),
			'\\' => Some(Keybind::Backslash),
			',' => Some(Keybind::Comma),
			'=' => Some(Keybind::Equal),
			'`' => Some(Keybind::GraveAccent),
			'[' => Some(Keybind::LeftBracket),
			']' => Some(Keybind::RightBracket),
			'-' => Some(Keybind::Minus),
			'.' => Some(Keybind::Period),
			';' => Some(Keybind::Semicolon),
			'/' => Some(Keybind::Slash),
			'!' => Some(Keybind::Num1),
			'@' => Some(Keybind::Num2),
			'#' => Some(Keybind::Num3),
			'$' => Some(Keybind::Num4),
			'%' => Some(Keybind::Num5),
			'^' => Some(Keybind::Num6),
			'&' => Some(Keybind::Num7),
			'*' => Some(Keybind::Num8),
			'(' => Some(Keybind::Num9),
			')' => Some(Keybind::Num0),
			'"' => Some(Keybind::Apostrophe),
			'|' => Some(Keybind::Backslash),
			'+' => Some(Keybind::Equal),
			'~' => Some(Keybind::GraveAccent),
			'{' => Some(Keybind::LeftBracket),
			'}' => Some(Keybind::RightBracket),
			'_' => Some(Keybind::Minus),
			'<' => Some(Keybind::Comma),
			'>' => Some(Keybind::Period),
			':' => Some(Keybind::Semicolon),
			'?' => Some(Keybind::Slash),
			' ' => Some(Keybind::Space),
			_ => None,
		},
		KeyCode::F(1) => Some(Keybind::F1),
		KeyCode::F(2) => Some(Keybind::F2),
		KeyCode::F(3) => Some(Keybind::F3),
		KeyCode::F(4) => Some(Keybind::F4),
		KeyCode::F(5) => Some(Keybind::F5),
		KeyCode::F(6) => Some(Keybind::F6),
		KeyCode::F(7) => Some(Keybind::F7),
		KeyCode::F(8) => Some(Keybind::F8),
		KeyCode::F(9) => Some(Keybind::F9),
		KeyCode::F(10) => Some(Keybind::F10),
		KeyCode::F(11) => Some(Keybind::F11),
		KeyCode::F(12) => Some(Keybind::F12),
		KeyCode::F(13) => Some(Keybind::F13),
		KeyCode::F(14) => Some(Keybind::F14),
		KeyCode::F(15) => Some(Keybind::F15),
		KeyCode::F(16) => Some(Keybind::F16),
		KeyCode::F(17) => Some(Keybind::F17),
		KeyCode::F(18) => Some(Keybind::F18),
		KeyCode::F(19) => Some(Keybind::F19),
		KeyCode::F(20) => Some(Keybind::F20),
		KeyCode::F(21) => Some(Keybind::F21),
		KeyCode::F(22) => Some(Keybind::F22),
		KeyCode::F(23) => Some(Keybind::F23),
		KeyCode::F(24) => Some(Keybind::F24),
		KeyCode::F(25) => Some(Keybind::F25),
		KeyCode::Down => Some(Keybind::Down),
		KeyCode::Left => Some(Keybind::Left),
		KeyCode::Right => Some(Keybind::Right),
		KeyCode::Up => Some(Keybind::Up),
		KeyCode::Tab | KeyCode::BackTab => Some(Keybind::Tab),
		KeyCode::Enter => Some(Keybind::Enter),
		KeyCode::Backspace => Some(Keybind::Backspace),
		KeyCode::Delete => Some(Keybind::Delete),
		KeyCode::Home => Some(Keybind::Home),
		KeyCode::End => Some(Keybind::End),
		KeyCode::Insert => Some(Keybind::Insert),
		KeyCode::PageDown => Some(Keybind::PageDown),
		KeyCode::PageUp => Some(Keybind::PageUp),
		KeyCode::CapsLock => Some(Keybind::CapsLock),
		KeyCode::Pause => Some(Keybind::Pause),
		KeyCode::ScrollLock => Some(Keybind::ScrollLock),
		KeyCode::NumLock => Some(Keybind::NumLock),
		KeyCode::Menu => Some(Keybind::Menu),
		KeyCode::PrintScreen => Some(Keybind::PrintScreen),
		_ => None,
	}
}

fn choice_value(control: &Control, checked: &[bool]) -> Value {
	let ControlSchema::Choice {
		variants, multiple, ..
	} = &control.schema
	else {
		return Value::Null;
	};

	if *multiple {
		Value::Array(
			variants
				.iter()
				.zip(checked)
				.filter(|(_, selected)| **selected)
				.map(|(variant, _)| {
					Value::String(variant.id.clone().unwrap_or_else(|| "null".to_string()))
				})
				.collect(),
		)
	} else {
		variants
			.get(
				checked
					.iter()
					.position(|selected| *selected)
					.unwrap_or(usize::MAX),
			)
			.and_then(|variant| variant.id.as_ref())
			.map(|id| Value::String(id.clone()))
			.unwrap_or(Value::Null)
	}
}

fn choice_value_matches(value: &Value, variant: &Variant, multiple: bool) -> bool {
	match (&variant.id, value) {
		(Some(id), Value::String(value)) => id == value,
		(None, Value::Null) => true,
		(None, Value::String(value)) if multiple => value == "null",
		_ => false,
	}
}

fn editor_text(schema: &ControlSchema, value: &Value) -> String {
	match schema {
		ControlSchema::String { .. } | ControlSchema::Path { .. } => {
			value.as_str().map(str::to_owned).unwrap_or_else(|| {
				if value.is_null() {
					String::new()
				} else {
					value.to_string()
				}
			})
		}
		ControlSchema::Number { .. } => {
			if value.is_null() {
				String::new()
			} else {
				value.to_string()
			}
		}
		ControlSchema::StringList => value
			.as_array()
			.map(|values| {
				values
					.iter()
					.map(|value| {
						value
							.as_str()
							.map(str::to_owned)
							.unwrap_or_else(|| value.to_string())
					})
					.collect::<Vec<_>>()
					.join("\n")
			})
			.unwrap_or_default(),
		ControlSchema::Json => {
			serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
		}
		ControlSchema::List { is_map, .. } => {
			let empty = if *is_map {
				Value::Object(Default::default())
			} else {
				Value::Array(Vec::new())
			};
			serde_json::to_string_pretty(if value.is_null() { &empty } else { value })
				.unwrap_or_else(|_| value.to_string())
		}
		_ => String::new(),
	}
}

fn parse_editor_value(control: &Control, text: &str) -> Result<Value, String> {
	match &control.schema {
		ControlSchema::String { lowercase } => {
			let value = if *lowercase {
				text.to_lowercase()
			} else {
				text.to_owned()
			};
			Ok(Value::String(value))
		}
		ControlSchema::Path { .. } => Ok(Value::String(text.to_owned())),
		ControlSchema::Number { min, max, step, .. } => {
			let value = if *step == 1.0 {
				let value = text
					.parse::<i64>()
					.map_err(|_| "Enter a whole number".to_string())?;
				value as f64
			} else {
				text.parse::<f64>()
					.map_err(|_| "Enter a valid number".to_string())?
			};
			if min.is_some_and(|min| value < min as f64) {
				return Err(format!("Value must be at least {}", min.unwrap()));
			}
			if max.is_some_and(|max| value > max as f64) {
				return Err(format!("Value must be at most {}", max.unwrap()));
			}
			if *step == 1.0 {
				text.parse::<i64>()
					.map(|value| Value::Number(value.into()))
					.map_err(|_| "Enter a whole number".to_string())
			} else {
				serde_json::Number::from_f64(value)
					.map(Value::Number)
					.ok_or_else(|| "Enter a finite number".to_string())
			}
		}
		ControlSchema::StringList => Ok(Value::Array(
			text.lines()
				.map(|line| Value::String(line.to_owned()))
				.collect(),
		)),
		ControlSchema::Json => {
			serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))
		}
		ControlSchema::List { is_map, .. } => {
			let value: Value =
				serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))?;
			let valid = if *is_map {
				value
					.as_object()
					.is_some_and(|values| values.values().all(Value::is_object))
			} else {
				value
					.as_array()
					.is_some_and(|values| values.iter().all(Value::is_object))
			};
			if valid {
				Ok(value)
			} else if *is_map {
				Err("Expected an object whose values are objects".to_string())
			} else {
				Err("Expected an array of objects".to_string())
			}
		}
		_ => Err(format!("Control '{}' cannot be edited", control.name)),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn control_list_scrolls_to_keep_selection_visible() {
		let controls = (0..3)
			.map(|index| Control {
				id: index.to_string(),
				name: format!("Control {index}"),
				..Control::default()
			})
			.collect::<Vec<_>>();
		let mut state = ListState::default();
		state.select(Some(2));
		let mut terminal =
			ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 2)).unwrap();

		terminal
			.draw(|frame| {
				let area = frame.area();
				render_control_list(&controls, &mut state, frame, area);
			})
			.unwrap();

		assert_eq!(state.offset(), 1);
	}

	#[test]
	fn keybind_editor_captures_a_key_and_saves_on_ctrl_enter() {
		let control = Control {
			id: "keybind".to_string(),
			name: "Keybind".to_string(),
			schema: ControlSchema::Keybind,
			..Control::default()
		};
		let mut editor = ControlEditor::new(control, Some(Value::String("a".to_string()))).unwrap();

		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
			ControlEditorEvent::Pending
		);
		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
			ControlEditorEvent::Save(Value::String("q".to_string()))
		);
	}

	#[test]
	fn keybind_editor_cancels_on_escape() {
		let control = Control {
			id: "keybind".to_string(),
			name: "Keybind".to_string(),
			schema: ControlSchema::Keybind,
			..Control::default()
		};
		let mut editor = ControlEditor::new(control, Some(Value::String("a".to_string()))).unwrap();

		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
			ControlEditorEvent::Cancel
		);
	}

	#[test]
	fn number_slider_can_reach_a_bound_between_steps() {
		let control = Control {
			id: "number".to_string(),
			name: "Number".to_string(),
			schema: ControlSchema::Number {
				min: Some(0.0),
				max: Some(10.0),
				step: 3.0,
				slider: true,
			},
			..Control::default()
		};
		let mut editor = ControlEditor::new(control, Some(Value::from(9))).unwrap();

		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
			ControlEditorEvent::Pending
		);
		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
			ControlEditorEvent::Save(Value::from(10.0))
		);
	}

	#[test]
	fn number_slider_rounds_fractional_steps_before_saving() {
		let control = Control {
			id: "number".to_string(),
			name: "Number".to_string(),
			schema: ControlSchema::Number {
				min: Some(0.0),
				max: Some(1.0),
				step: 0.1,
				slider: true,
			},
			..Control::default()
		};
		let mut editor = ControlEditor::new(control, Some(Value::from(0.2))).unwrap();

		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
			ControlEditorEvent::Pending
		);
		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
			ControlEditorEvent::Save(Value::from(0.3))
		);
	}

	#[test]
	fn number_slider_can_save_a_decimal_minimum() {
		let control = Control {
			id: "number".to_string(),
			name: "Number".to_string(),
			schema: ControlSchema::Number {
				min: Some(0.3),
				max: Some(0.5),
				step: 0.1,
				slider: true,
			},
			..Control::default()
		};
		let mut editor = ControlEditor::new(control, Some(Value::from(0.4))).unwrap();

		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
			ControlEditorEvent::Pending
		);
		assert_eq!(
			editor.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
			ControlEditorEvent::Save(Value::from(0.3))
		);
	}
}
