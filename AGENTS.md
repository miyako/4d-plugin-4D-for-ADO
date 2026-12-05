# Agent instructions

Plugin build, test-project and release-pipeline conventions come from the
pinned template: read [4d-plugin-template/SKILL.md](4d-plugin-template/SKILL.md)
first.

* The files listed in `.github/plugin-pipeline-generated.json` are generated.
  Change `.github/plugin-pipeline.json` and regenerate with
  `python3 4d-plugin-template/scripts/generate_plugin_pipeline.py --config .github/plugin-pipeline.json --output "$PWD" --update-managed`;
  never edit them by hand.
* `.github/workflows/gateway.yml` is consumer-owned (Rust gateway, client and
  protocol tests).
* After changing Rust dependencies or `Cargo.lock`, run
  `python3 scripts/third_party_notices.py` and commit the notice.
* Never run the release-secret helper or handle signing credentials.
