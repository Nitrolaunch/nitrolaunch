use nitrolaunch::{
	plugin_crate::control::{Control, ControlSchema, ControlledConfig},
	shared::{NitroIcon, SubstringExt},
};
use ratatui::{
	Frame,
	layout::{Constraint, Layout, Rect},
	style::{
		Color::{DarkGray, Green, LightBlue, Red},
		Style,
	},
	text::{Line, Span},
};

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
