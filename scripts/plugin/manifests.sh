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
