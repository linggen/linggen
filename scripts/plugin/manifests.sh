# Sourced, never run. The plugin manifests that carry the engine's version:
# ONE list, read by build-plugin.sh (stamps them), release.sh (commits them)
# and plugin-check.sh (fails when one disagrees). A new host's manifest is
# added here and nowhere else. Paths are from the repo root.
PLUGIN_MANIFESTS=(
  plugins/linggen/.claude-plugin/plugin.json
  plugins/linggen/.codex-plugin/plugin.json
  plugins/linggen/.antigravity-plugin/plugin.json
  plugins/linggen/.cursor-plugin/plugin.json
)

# plugin_ahead PLUGIN ENGINE — true when the plugin is a later patch of the
# engine's own X.Y. A plugin fix reaches people from the marketplace (main)
# without an engine release, so it may lead by patches; never by X or Y, and
# never lag. The one rule: plugin-check.sh accepts it, build-plugin.sh keeps it.
plugin_ahead() {
  local p="${1#v}" e="${2#v}"
  [[ "$p" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$e" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || return 1
  [ "${p%.*}" = "${e%.*}" ] && [ "${p##*.}" -gt "${e##*.}" ]
}
