#![warn(missing_docs)]

//! This crate contains shared data for the other Nitrolaunch crates
//!
//! # Features:
//!
//! - `schema`: Enable generation of JSON schemas using the `schemars` crate

/// Schema definitions for modifiable values
pub mod control;
/// Filesystem
pub mod io;
/// Operating Java memory arguments
pub mod java_args;
/// Keybind definitions and conversions
pub mod keybinds;
/// Tools for languages and language detection
pub mod lang;
/// Enums for modifications to the game
pub mod loaders;
/// Manual file downloading for projects that don't allow automatic downloads
pub mod manual_files;
/// Common Mojang / Microsoft API types
pub mod minecraft;
/// Finding viable Nitrolaunch executables for launching instances
pub mod nitro_executable;
/// Nitrolaunch output
pub mod output;
/// Common package constructs
pub mod pkg;
/// Other utilities
pub mod util;
/// Tools for working with UUIDs
pub mod uuid;
/// Tools for dealing with version patterns
pub mod versions;

use std::{borrow::Cow, fmt::Display, ops::Range, str::FromStr};

use anyhow::anyhow;
#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::util::to_string_json;

/// The Later<T> enum
pub mod later {
	/// An enum very similar to `Option<T>` that lets us access it with an easier assertion.
	/// It is meant for data that we know should already be full at some point.
	#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
	pub enum Later<T> {
		/// The Later does not contain a value
		#[default]
		Empty,
		/// The later does contain a value
		Full(T),
	}

	impl<T> Later<T> {
		/// Construct an empty Later
		#[inline(always)]
		pub fn new() -> Self {
			Self::Empty
		}

		/// Fill the Later with a value
		#[inline(always)]
		pub fn fill(&mut self, value: T) {
			*self = Self::Full(value);
		}

		/// Fill the Later with a function if it is not full already
		pub fn ensure_full(&mut self, f: impl Fn() -> T) {
			if self.is_empty() {
				self.fill(f());
			}
		}

		/// Clear the Later
		#[inline(always)]
		pub fn clear(&mut self) {
			*self = Self::Empty;
		}

		/// Takes the value in the Later
		#[inline(always)]
		pub fn take(&mut self) -> Option<T> {
			std::mem::replace(self, Self::Empty).into_option()
		}

		/// Checks if the Later does not contain a value
		#[must_use]
		#[inline(always)]
		pub fn is_empty(&self) -> bool {
			matches!(self, Self::Empty)
		}

		/// Checks if the Later does contain a value
		#[must_use]
		#[inline(always)]
		pub fn is_full(&self) -> bool {
			matches!(self, Self::Full(..))
		}

		/// Grab the value inside and panic if it isn't there
		#[inline(always)]
		pub fn get(&self) -> &T {
			if let Self::Full(value) = self {
				value
			} else {
				self.fail();
			}
		}

		/// Grab the value inside mutably and panic if it isn't there
		#[inline(always)]
		pub fn get_mut(&mut self) -> &mut T {
			if let Self::Full(value) = self {
				value
			} else {
				self.fail();
			}
		}

		/// Grab the value inside without a reference and panic if it isn't there
		#[inline(always)]
		pub fn get_val(self) -> T {
			if let Self::Full(value) = self {
				value
			} else {
				self.fail();
			}
		}

		/// Converts to an `Option<T>`
		#[inline(always)]
		pub fn into_option(self) -> Option<T> {
			match self {
				Self::Empty => None,
				Self::Full(val) => Some(val),
			}
		}

		#[cold]
		fn fail(&self) -> ! {
			panic!("Value in Later<T> does not exist");
		}
	}

	impl<T: Clone> Later<T> {
		/// Grab the value by cloning and panic if it isn't there
		pub fn get_clone(&self) -> T {
			if let Self::Full(value) = self {
				value.clone()
			} else {
				self.fail();
			}
		}
	}

	#[cfg(test)]
	mod tests {
		use super::*;

		#[test]
		fn test_later_fill() {
			let mut later = Later::new();
			later.fill(7);
			later.get();
		}

		#[test]
		#[should_panic(expected = "Value in Later<T> does not exist")]
		fn test_later_fail() {
			let later: Later<i32> = Later::new();
			later.get();
		}
	}
}

/// Extension trait for string slices to get substrings
pub trait SubstringExt {
	/// Gets a substring of the string slice without panicking on out-of-bounds ranges. Out-of-bounds ranges will be clamped to the string slice's bounds.
	fn substring(&self, range: Range<usize>) -> &str;

	/// Same as substring but adds an ellipsis if the substring was shortened
	fn substring_ellipsis(&self, range: Range<usize>) -> Cow<'_, str>;
}

impl SubstringExt for str {
	fn substring(&self, range: Range<usize>) -> &str {
		let len = self.len();
		let start = range.start.min(len);
		let end = range.end.min(len);
		&self[start..end]
	}

	fn substring_ellipsis(&self, range: Range<usize>) -> Cow<'_, str> {
		let substring = self.substring(range);
		if substring.len() < self.len() {
			Cow::Owned(format!("{}...", substring))
		} else {
			Cow::Borrowed(substring)
		}
	}
}

/// An icon available in the CLI or GUI
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum NitroIcon {
	AngleDown,
	AngleLeft,
	AngleRight,
	Animal,
	ArrowDown,
	ArrowLeft,
	ArrowRight,
	Asterisk,
	Audio,
	Book,
	Box,
	BoxDot,
	BoxHighlight,
	BoxPlus,
	Building,
	Burger,
	Bus,
	Chair,
	Check,
	Checkbox,
	CheckboxFill,
	Connections,
	Controller,
	Copy,
	Couch,
	Cross,
	CurlyBraces,
	Cycle,
	Delete,
	Diagram,
	Dice,
	Download,
	Dumbbell,
	Edit,
	Ellipsis,
	Error,
	Feather,
	File,
	FileCross,
	Filter,
	Folder,
	Font,
	Fork,
	Fullscreen,
	Gear,
	Globe,
	Graph,
	Grid,
	Hashtag,
	Heart,
	Helmet,
	Home,
	Honeycomb,
	Info,
	Jigsaw,
	Key,
	Language,
	Lightning,
	Link,
	LinkBroken,
	Lock,
	LockOpen,
	Login,
	Logo,
	Logout,
	ManRun,
	ManWalk,
	MapPin,
	Menu,
	Microphone,
	Minecraft,
	Minus,
	Moon,
	MultipleUsers,
	Notification,
	Palette,
	Picture,
	Pin,
	Play,
	Plus,
	Popout,
	Properties,
	QuestionMark,
	Refresh,
	Rocket,
	Scale,
	Scroll,
	Search,
	Server,
	Shuffle,
	SpeechBubble,
	Speed,
	Spinner,
	Star,
	Stop,
	Sun,
	Sword,
	Tag,
	Text,
	TextAlignCenter,
	Trash,
	Upload,
	User,
	Warning,
	Window,
}

impl Display for NitroIcon {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", to_string_json(&self))
	}
}

/// Minecraft game side, client or server
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Deserialize, Serialize, Default)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Side {
	/// The default game
	#[default]
	Client,
	/// A dedicated server
	Server,
}

impl Side {
	/// Parse a Side from a string
	pub fn parse_from_str(string: &str) -> Option<Self> {
		match string {
			"client" => Some(Self::Client),
			"server" => Some(Self::Server),
			_ => None,
		}
	}

	/// Print a side to a pretty string
	pub fn to_string_pretty(&self) -> &'static str {
		match self {
			Self::Client => "Client",
			Self::Server => "Server",
		}
	}
}

impl FromStr for Side {
	type Err = anyhow::Error;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		Self::parse_from_str(s).ok_or(anyhow!("Not a valid side"))
	}
}

impl Display for Side {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(
			f,
			"{}",
			match self {
				Self::Client => "client",
				Self::Server => "server",
			}
		)
	}
}

/// Types and structs for IDs of and references to things
pub mod id {
	use std::sync::Arc;

	/// The ID for an instance
	pub type InstanceID = Arc<str>;

	/// The ID for a template
	pub type TemplateID = Arc<str>;
}

/// How deeply to update
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpdateDepth {
	/// Only download things if they aren't there. Don't update versions of anything.
	#[default]
	Shallow,
	/// Check for new versions of things and update to them if the version is not fixed.
	/// Otherwise, don't redownload anything.
	Full,
	/// Force redownloading all files
	Force,
}

/// Parts of an instance to update
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
pub struct UpdateFacets {
	/// Whether to update instance files
	pub instance: bool,
	/// Whether to update templates
	pub templates: bool,
	/// Whether to update packages
	pub packages: bool,
	/// Whether to update the modpack
	pub modpack: bool,
}

impl UpdateFacets {
	/// Facets with all facets enabled
	pub fn all() -> Self {
		Self {
			instance: true,
			templates: true,
			packages: true,
			modpack: true,
		}
	}

	/// Only update packages
	pub fn packages() -> Self {
		Self {
			instance: false,
			templates: false,
			packages: true,
			modpack: false,
		}
	}

	/// Only update content
	pub fn content() -> Self {
		Self {
			instance: false,
			templates: false,
			packages: true,
			modpack: true,
		}
	}

	/// Only update the modpack
	pub fn modpack() -> Self {
		Self {
			instance: false,
			templates: false,
			packages: false,
			modpack: true,
		}
	}

	/// Creates facets from flags, i.e. if any of the flags are true, turns off instance updating. If all of the flags are false, sets all of them to true
	pub fn from_flags(templates: bool, packages: bool, modpack: bool) -> Self {
		let all_false = !templates && !packages && !modpack;
		let any_true = templates || packages || modpack;

		let template = if all_false { true } else { templates };
		let packages = if all_false { true } else { packages };
		let modpack = if all_false { true } else { modpack };

		Self {
			instance: !any_true,
			templates: template,
			packages,
			modpack,
		}
	}
}

impl Default for UpdateFacets {
	fn default() -> Self {
		Self::all()
	}
}
