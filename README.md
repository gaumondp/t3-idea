# T3-Idea

<img src="plugin/icon.svg" width="48" height="48" alt="T3-Idea icon: a white T3 and a wrench on TYPO3 orange">

**A TYPO3-centric plugin for TypoScript, Fluid, XLIFF and TCA.**

T3-Idea is a plugin for [OpenIDEA](https://github.com/l0ng-ai/openidea), an IDE with a Rust core and an IntelliJ-style keymap. It brings TYPO3 13 and 14 support to OpenIDEA: TypoScript and TSconfig, Fluid, XLIFF labels, TCA, `Services.yaml` and TYPO3 14 conformance checks. It needs OpenIDEA 0.1.56 or later (plugin API 1.19).

T3-Idea is an independent project. It is not affiliated with or endorsed by the TYPO3 Association; TYPO3 is a trademark of the TYPO3 Association.

## Features

### TypoScript and TSconfig

- `.typoscript`, `.tsconfig`, `setup.txt` and `constants.txt` files are recognised.
- Highlighting, structure view, breadcrumbs, folding, comment shortcuts and a formatter (2 spaces, like the TYPO3 core).
- Completion of object types and their properties (PAGE, FLUIDTEMPLATE, PAGEVIEW, COA, TEXT, HMENU, data processors, stdWrap, typolink, TSconfig `mod`, `TCEFORM`, `TCEMAIN`, `options`), of keys set anywhere in the project, of constants after `{$` (constants files and site settings), and of `EXT:` paths.
- Go to definition: an object path to where it is set (copies and references included), a constant to its definition, `@import` to the matching files, `Vendor\Ext\Class->method` to the PHP method.
- Hover: property description and type, constant value.
- Problems: unclosed block, stray `}`, missing operator, `*/` that closes no comment, missing `@import` or `EXT:` target, undefined constant.
- Quick fix: `<INCLUDE_TYPOSCRIPT:` to `@import`, offered only when it loads the same TypoScript: an `EXT:` file ending in `.typoscript` or `.tsconfig`, without a condition. A `.txt` or `.ts` file, a path outside an extension or a `DIR:` include must be renamed or moved first (see the [TYPO3 migration guide](https://docs.typo3.org/c/typo3/cms-core/main/en-us/Changelog/13.4/Deprecation-105171-INCLUDE_TYPOSCRIPTTypoScriptSyntax.html)).
- Snippets for frequent constructions.

### Fluid

- Highlighting of inline syntax `{...}` without disturbing `{{ vue }}` or `${js}`.
- ViewHelper completion (tags and inline calls) with required arguments, and argument completion with type and description.
- Namespaces resolved like TYPO3: `f` and `core`, `ext_localconf.php`, `{namespace}`, `xmlns` and a setting for extra ones.
- Go to definition: ViewHelper to its class, argument to `registerArgument()`, partial, layout and section names to their files. Root paths come from the extension and from TypoScript `*RootPaths`, and names are resolved like Fluid (first letter upper case, own extension first).
- Completion of partial, layout and section names and of variables.
- Problems: unknown ViewHelper (only where every class of the prefix is known), missing partial or layout, missing required argument. Templates whose roots come from a third-party extension are not checked, to avoid false reports.
- Fluid components (Fluid 4 collections): tag and parameter completion, navigation, missing required parameter.
- Intentions: inline syntax to tag syntax and back, HTML comment to `<f:comment>`.
- Gutter markers: where a partial, layout or template is used; controller action to its template and back.
- `<core:icon identifier="...">` completion and navigation from every `Configuration/Icons.php`. The 16 core icon families are known.

### Labels (XLIFF)

- Go to definition from `LLL:EXT:...:key` and from short keys in `f:translate` and `LocalizationUtility::translate()` to the `<trans-unit>`.
- Completion of language files after `LLL:` and of keys with their source text.
- Hover with every translation of a label.
- Problems: missing file or key (with a quick fix that creates the `<trans-unit>`), labels missing from a translation (one finding per file), labels left over in a translation.
- Gutter marker on each `<trans-unit>` with its usages.

### TCA, `Services.yaml` and PHP

- TCA files: completion of keys and values (`type`, `renderType`, `eval`, table and field names), navigation from `foreign_table`, `allowed` and `showitem`, and problems for unknown fields or palettes in `showitem` (a missing comma is named as such).
- `Services.yaml`: navigation from classes, `@service` references, `resource` and `exclude` paths, and quick fixes that move tags to PHP attributes where the target TYPO3 version supports them. The service definition stays (`Vendor\Ext\Class: ~`) when the moved key was its only one.
- PHP gutter markers showing how and where a class is registered as a service.
- Backend route names and icon identifiers: completion and navigation.
- Conformance checks for the TYPO3 version each extension declares in `composer.json`: `$GLOBALS['TSFE']`, `@inject`, `ObjectManager`, Extbase doc annotations, `$GLOBALS['TCA']` in base TCA files, renamed backend module parents, missing `declare(strict_types=1)`. Bundled libraries under `Resources/` are not checked.

### Everywhere

- `EXT:` references are clickable in any file.
- File templates: TypoScript file, TSconfig file, event listener, console command, PSR-15 middleware, Extbase controller, ViewHelper, Fluid template.

## Known limits

- TypoScript stored in the database (`sys_template`) cannot be read: the plugin API has no database access.
- No type hints for `GeneralUtility::makeInstance()`: the plugin API has no type provider.
- OpenIDEA's HTML server can report Fluid expressions in some HTML attributes; a plugin cannot remove another server's problems.
- Renaming a label key and folding labels to their text are not available yet.
- After reloading the plugin, a file that was already open shows its problems again after an edit or once reopened. Files opened later are checked as soon as the project is indexed (a few seconds).

## Permissions

T3-Idea requires two low-risk capabilities, accepts one optional capability, and asks for nothing else: no network and no program execution. Files change only through quick fixes you apply. The plugin keeps one small file in its private plugin folder (the list of files whose problems it published), which needs no capability.

| Capability | Why |
|---|---|
| `project.read` | Reads the TYPO3 extensions of the open project (`composer.json`, TypoScript, Fluid, labels, TCA, `Services.yaml`) to build its indexes. |
| `events` | Rebuilds those indexes in the background when a file opens or files change, so the editor never waits for them. |
| `clipboard` | Optional. Copies the debug report when you run **T3-Idea: Copy Debug Report**. Without it, the report is only shown in the tab **Output: T3-Idea**. |

## Debug mode

When something does not work (no highlighting, no problems reported, no indexing):

1. Turn on **Debug mode** in **Settings › Plugins › T3-Idea**, then close Settings.
2. Reproduce the problem.
3. In the project window, open **Find Action** (default IntelliJ keymap: <kbd>⇧⌘A</kbd> on macOS, <kbd>Ctrl+Shift+A</kbd> on Windows). The shortcut of your keymap is listed in **Settings › Keymap** under Find Action.
4. Type `Copy Debug Report` and run **T3-Idea: Copy Debug Report**. The tab **Output: T3-Idea** opens with the report, and the report is copied to the clipboard.

Run the command from the project window. The **Run** button beside the command in **Settings › Plugins** runs it in the Settings window, which has no editor: the report is copied, but the tab does not open.

- Only anomalies are noted, never every call: a slow editor call, a call right after an indexing, a highlight answer with no token for a text that has content, an unknown language, a project where no TYPO3 extension is found, a refused publication of problems, an invalid setting.
- Each note is stored in the **T3-Idea** output and written to the IDE log at Info level (in a remote window such as WSL, the log of the server: `~/.openidea/logs/server-<key>.log`).
- The command also opens the output as an editor tab titled **Output: T3-Idea** (the IDE only shows it when a plugin opens it, so it is the only place to read the stored notes). Without the `clipboard` capability, copy the report from that tab.
- The report holds the plugin and plugin API versions, the granted capabilities, the plugin's settings and the latest 50 notes. It holds no file content, and paths are cut to the file name. The notes are kept in memory: after OpenIDEA reclaims the idle plugin they start again.
- The plugin cannot see a call that OpenIDEA never made, or a plugin that never started. If the report says `no anomaly recorded`, check the plugin's status in **Settings › Plugins** (status, call statistics, permissions still to accept).

To help the developer, open an issue at https://github.com/gaumondp/t3-idea/issues and paste the report. Add your OpenIDEA version, your operating system and whether the project is open in a remote window (WSL, SSH, container).

## How it is tested

- **Unit tests** for the logic crates (`crates/`: TypoScript parser, Fluid, labels, project files). They run on the host with `cargo test --workspace`.
- **Plugin tests** against the mock host of the OpenIDEA SDK: every provider, the background indexing and the published problems, without starting the IDE (`cd plugin && cargo test`).
- **Real-project audit**: an ignored test runs every provider on every file of a real TYPO3 project (more than 3,000 files) and reports crashes, slow calls and every problem found. It was used to remove false reports. On that project it runs without a crash, and the slowest editor call is under 20 ms (plugin time only; the IDE drops answers after 50 ms). It needs a project path and keeps its report outside the repository:

  ```sh
  cd plugin
  T3_AUDIT_ROOT=/path/to/extensions T3_AUDIT_OUT=/tmp/audit.md \
    cargo test --release --test audit -- --ignored --nocapture
  ```

- **Live checks in OpenIDEA**, by hand and through OpenIDEA's MCP server, following a written test grid.
- **Gates before each commit**: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the tests, and `openidea-plugin build`, which validates the package like an install.

Changes are made test first: a test that fails without the change, then the change.

## Build from source

Rust with the `wasm32-wasip2` target and the `openidea-plugin` tool:

```sh
cargo test --workspace                 # logic crates
cd plugin && cargo test                # plugin, against the SDK mock host
openidea-plugin build                  # dist/plugin.wasm, validated like an install
openidea-plugin link                   # load the folder in OpenIDEA (Settings › Plugins)
```

## Contributing

Bug reports and feature requests are welcome in the issue tracker; the templates ask for what is needed to reproduce a problem.

## Inspiration

T3-Idea does not copy code from the projects below. They are functional references and sources of ideas. Licences are checked before any data or code from a third-party project is reused.

| Project | What it inspired | Licence |
|---|---|---|
| [phse/t3-toolkit](https://github.com/phse/t3-toolkit) | Scope of TYPO3 support in an IDE: TypoScript language, Fluid, TCA, labels, `Services.yaml`, generators | Apache 2.0 |
| [cedricziel/idea-php-typo3-plugin](https://github.com/cedricziel/idea-php-typo3-plugin) | TYPO3 CMS, Fluid and TypoScript plugins for IntelliJ and PhpStorm; routes, icons, generators | MIT |
| [onza/typo3-typoscript](https://github.com/onza/typo3-typoscript) | TypoScript and TSconfig support for the Zed editor: grammar, snippets, keyword language server | MIT |
| [Teddytrombone/tree-sitter-typoscript](https://github.com/Teddytrombone/tree-sitter-typoscript) | TypoScript grammar for tree-sitter | See repository |
| [martin-helmich/typo3-typoscript-parser](https://github.com/martin-helmich/typo3-typoscript-parser) and [typo3-typoscript-lint](https://github.com/martin-helmich/typo3-typoscript-lint) | TypoScript parsing and lint rules | See repositories |
| [benjaminkott/vscode-typo3-typoscript](https://github.com/benjaminkott/vscode-typo3-typoscript) | TypoScript syntax support for VS Code | See repository |
| [TYPO3 TypoScript Reference](https://github.com/TYPO3-Documentation/TYPO3CMS-Reference-Typoscript) | Reference for objects and properties | See repository |
| [OpenIDEA plugin documentation and official plugins](https://github.com/l0ng-ai/openidea) | Plugin model, extension points, examples | Apache 2.0 |

## Licence

[Apache License 2.0](LICENSE): use, modify and redistribute it for any purpose, commercial included, with an explicit patent grant.
