# Configuration Reference

Nitrolaunch can be configured by editing the `nitro.json` file in your config directory. On Linux, this directory is `${XDG_CONFIG_DIR}/nitro/` (usually `~/.config/nitro/`). On Windows, the config file will be in `%APPDATA%/Roaming/nitro/`. Note that these paths are only relevant for the official CLI, as any implementation can (and should) change these directories to whatever they want.

## Basic structure

When you first run a command that reads from the config, a default configuration file will be created. The general structure of the config file looks like this:

```
{
	"accounts": {
		"account": { ... }
	},
	"default_account": ...,
	"instances": {
		"instance": { ... }
	},
	"instance_groups": {
		"group": [ ... ]
	},
	"preferences": { ... }
}
```

- `instance_groups`: Named groups of instance IDs that can be used to easily refer to multiple instances

Template configuration is stored in the `templates/<id>/template.json` directories under the config directory. `_base` is the reserved template whose configuration is inherited by local instances and root templates.

For compatibility, legacy top-level `templates` and `base_template` fields are still accepted and migrated to the directory-based template storage. The legacy `base_template` field becomes `_base`.

## Accounts

Accounts are defined in the `accounts` object in the base of the config. Account structure looks like this:

```
"id": {
	"type": "microsoft" | "demo"
}
```

- `id`: The unique identifier of the account that will be referenced in commands.
- `type`: What type of account this is. Can be any of the following:
  - `"microsoft"`: A normal Minecraft account
  - `"demo"`: An account that owns a demo of the game

There is a field called `default_account` where you should specify which account you are currently using. Otherwise, Nitrolaunch will not know which account to start the game with by default and you will have to specify it every time.

## Instances

Instances are defined in the id-value format underneath the `instances` object of the config. They look like this:

```
"id": {
	"type": "client" | "server",
	"from": string | [string],
	"version": string,
	"name": string,
	"icon": string,
	"loader": string,
	"package_stability": "stable" | "latest",
	"launch": {
		"args": {
			"jvm": [string] | string,
			"game": [string] | string
		},
		"memory": string | {
			"init": string,
			"max": string
		},
		"env": { ... },
		"wrapper": {
			"cmd": string,
			"args": [string]
		},
		"java": "auto" | "system" | "adoptium" | string,
		"quick_play": {
			"type": "world" | "server" | "realm",
			"world": string,
			"server": string,
			"port": string,
			"realm": string
		},
		"use_log4j_config": bool
	},
	"window": {
		"resolution": {
			"width": integer,
			"height": integer
		}
	},
	"datapack_folder": string,
	"packages": [ ... ],
	"overrides": {
		"suppress": [string],
		"force": [string]
	},
	"game_dir": string
}
```

All fields are optional unless stated otherwise.

- `type` (Required): The type of the instance, either `"client"` or `"server"`.
- `from`: A [template](#templates) or multiple templates to derive configuration from. The config from each template will be applied in order, and then the config for this instance will be applied last.
- `version`: The Minecraft version of the instance. Can use `"latest"` or `"latest_snapshot"` as special identifiers to get the latest version. This is technically a required field, but can be derived from a template instead.
- `name`: A custom display name for this instance. Has no rules and does not have to be unique.
- `icon`: A path to an icon file for this instance. Should be square and in a common format like PNG or JPEG.
- `loader`: The loader for the instance. Check [the loader list](loaders.md) for which ones are available. This string can also be formatted as `loader@version` to request a specific version pattern of the loader.
- `package_stability`: Global stability setting for all packages in this instance. Defaults to `"latest"`.
- `launch`: Options that modify the game execution.
- `launch.args`: Custom arguments that will be passed to the Java Virtual Machine and game. Each one is optional and can either be a string of arguments separated by spaces or a list.
- `launch.memory`: Memory sizes for the Java heap initial and maximum space. Use a string to set both (recommended), or set them individually using an object. These follow the same format as the Java arguments (e.g. `1024M` or `10G`) and should be preferred to using custom arguments as it allows Nitrolaunch to do some extra things.
- `launch.env`: A map of strings to strings that let you set environment variables for the game program.
- `launch.wrapper`: A command to wrap the launch command in. Set the command and its arguments.
- `launch.java`: The Java installation you would like to use. Can either be one of `"auto"`, `"system"`, `"adoptium"`, the ID of a custom plugin Java, or a path to a custom Java installation. Defaults to `"auto"`, which automatically picks or downloads the best Java flavor for your system. The `"system"` setting will try to find an existing installation on your system, and will fail if it doesn't find one. If the system setting doesn't find Java even though you know it is installed, let us know with an issue. The custom Java path must have the JVM executable at `{path}/bin/java`.
- `launch.use_log4j_config`: Whether to use Mojang's config for Log4J on the client. Defaults to false.
- `datapack_folder`: Make Nitrolaunch install datapack type addons to this folder instead of every existing world. This provides better behavior than the default one, but requires a modification of some sort that enables global datapacks. This path is relative to the game directory of the instance (`.minecraft` or the folder where the server.properties is).
- `packages`: Packages to install on this instance.
- `overrides`: Manual overrides made to packages installed on this instance to give you more control in case something goes wrong
- `overrides.suppress`: Packages in this list will not be installed. Nitrolaunch may say that it was installed at the end, but these packages will never be evaluated. Useful if you want to install a package dependency manually.
- `overrides.force`: Packages in this list will be forcefully installed, even if the Minecraft version, loader, other packages, etc. are not compatible. However, you must also specify a content version for these packages.
- `game_dir`: Override for the game file directory (.minecraft or the server directory). By default, is stored in the `instances` dir in the Nitro data folder.

## Templates

Templates allow you to easily share configuration between instances and keep them in sync without having to rewrite the same thing many times. Instances and templates can use the `from` field to derive from other templates in a composable manner. Templates are listed in the same id-value format as instances under the `templates` object. They look like this:

```
"id": {
	InstanceConfig...,
	"packages": [ ... ] | {
		"global": [ ... ],
		"client": [ ... ],
		"server": [ ... ]
	},
	"loader": {
		"client": string,
		"server": string
	} | "string"
}
```

- `InstanceConfig`: Templates have all of the same fields as instances, which they provide to instances that derive them
- `packages` (Optional): Can either be a list of packages to apply to every instance in the template, or an object of multiple lists with a different set of packages for each type of instance. The `global` key will apply to every instance.
- `loader` (Optional): Can be the same format as an instance, or a different loader for client and server. Loader versions are still allowed.

## Packages

Packages are specified in an instance's package list or for a template in its packages list. Each package has two valid forms:

```
"id"
```

or

```
{
	"id": string,
	"type": string,
	"features": [string],
	"use_default_features": bool,
	"permissions": "restricted" | "standard" | "elevated",
	"stability": "stable" | "latest",
	"worlds": [string],
	"optional": bool
}
```

In most cases the first form is all you need. If you want more control over how the package works, use the second form.

- `id`: The identifier for the package. It is very important that this field is correct for the package to work. A content version can be specified for the package in the form of `package@version`.
- `type`: The type of the package, currently only allowing a standard `"repository"` package.
- `features` (Optional): A list of strings for package features that you would like to enable.
- `use_default_features` (Optional): Whether or not to use the default features of this package. `true` by default.
- `permissions` (Optional): The amount of control you would like to give this package. Can be `"restricted"`, `"standard"`, or `"elevated"`. Packages you do not trust should be given the `"restricted"` level. Packages that you trust and want to provide access to special commands for can be given `"elevated"`. Defaults to `"standard"`.
- `stability` (Optional): Specify whether you want this package to use development versions of addons or not. Defaults to using the `package_stability` setting from the instance.
- `worlds` (Optional): A list of worlds to only apply addons like datapacks to. If left empty (the default), will apply to all worlds in the instance.
- `optional` (Optional): Whether this package can be skipped if it has errors. Note that this can cause mods to have unmet dependency errors if they depend on an optional package that fails to install.

## Preferences

In this section you can set preferences for how the whole program will work. The format looks like this, and all fields are optional:

```
{
	"repositories": {
		"preferred": [],
		"backup": [],
		"enable_core": boolean,
		"enable_std": boolean
	},
	"language": language
}
```

- `repositories`: Add custom package repositories other than the default ones. Repositories in `preferred` are placed before the default ones and repositories in `backup` are placed after. A repository is specified like this:

```
{
	"id": string,
	"url": string,
	"path": string
}
```

Either `url` or `path` must be set. `path` allows you to have repository indices on your local machine.
The URL should start with `http://` or `https://`. Port specifiers (`:123`) are allowed. You can also use sub-paths of a URL like `https://example.com/foo` to use multiple repositories from the same site.

- `repositories.enable_core`: Whether to enable the internal package repository. Defaults to true.
- `repositories.enable_std`: Whether to enable the standard package repository. Defaults to true.
- `language`: Select what language to use for Nitrolaunch. This will affect translations for many messages if you have a translation plugin installed, and also allows packages to do things like install additional language resource packs based on your language. By default, Nitrolaunch will try to auto-detect your system language. If this fails, it will fall back to American English. Possible values are: `"afrikaans"`, `"arabic"`, `"asturian"`, `"azerbaijani"`, `"bashkir"`, `"bavarian"`, `"belarusian"`, `"bulgarian"`, `"breton"`, `"brabantian"`, `"bosnian"`, `"catalan"`, `"czech"`, `"welsh"`, `"danish"`, `"austrian_german"`, `"swiss_german"`, `"german"`, `"greek"`, `"australian_english"`, `"canadian_english"`, `"british_english"`, `"new_zealand_english"`, `"pirate_speak"`, `"upside_down"`, `"american_english"`, `"anglish"`, `"shakespearean"`, `"esperanto"`, `"argentinian_spanish"`, `"chilean_spanish"`, `"ecuadorian_spanish"`, `"european_spanish"`, `"mexican_spanish"`, `"uruguayan_spanish"`, `"venezuelan_spanish"`, `"andalusian"`, `"estonian"`, `"basque"`, `"persian"`, `"finnish"`, `"filipino"`, `"faroese"`, `"canadian_french"`, `"european_french"`, `"east_franconian"`, `"friulian"`, `"frisian"`, `"irish"`, `"scottish_gaelic"`, `"galician"`, `"hawaiian"`, `"hebrew"`, `"hindi"`, `"croatian"`, `"hungarian"`, `"armenian"`, `"indonesian"`, `"igbo"`, `"ido"`, `"icelandic"`, `"interslavic"`, `"italian"`, `"japanese"`, `"lojban"`, `"georgian"`, `"kazakh"`, `"kannada"`, `"korean"`, `"kolsch"`, `"cornish"`, `"latin"`, `"luxembourgish"`, `"limburgish"`, `"lombard"`, `"lolcat"`, `"lithuanian"`, `"latvian"`, `"classical_chinese"`, `"macedonian"`, `"mongolian"`, `"malay"`, `"maltese"`, `"nahuatl"`, `"low_german"`, `"dutch_flemish"`, `"dutch"`, `"norwegian_nynorsk"`, `"norwegian_bokmal"`, `"occitan"`, `"elfdalian"`, `"polish"`, `"brazilian_portuguese"`, `"european_portuguese"`, `"quenya"`, `"romanian"`, `"russian_pre_revolutionary"`, `"russian"`, `"rusyn"`, `"northern_sami"`, `"slovak"`, `"slovenian"`, `"somali"`, `"albanian"`, `"serbian"`, `"swedish"`, `"upper_saxon_german"`, `"silesian"`, `"tamil"`, `"thai"`, `"tagalog"`, `"klingon"`, `"toki_pona"`, `"turkish"`, `"tatar"`, `"ukrainian"`, `"valencian"`, `"venetian"`, `"vietnamese"`, `"yiddish"`, `"yoruba"`, `"chinese_simplified"`, `"chinese_traditional_hong_kong"`, `"chinese_traditional_taiwan"`, `"malay_jawi"`.
