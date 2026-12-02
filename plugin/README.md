# T3-Idea (plugin package)

The OpenIDEA package of T3-Idea: `plugin.toml`, the providers in `src/`, languages, snippets,
file templates and the settings schema. Features, permissions and tests are described in the
[main README](../README.md).

```sh
cargo test                       # against the SDK's mock host
openidea-plugin build            # → dist/plugin.wasm, validated like an install
openidea-plugin link             # load this folder in the IDE (Settings › Plugins)
```
