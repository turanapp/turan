#!/bin/sh
set -eu
: "${TURAN_BITWARDEN_TEST_DIR:?Set an absolute path to the bitwarden-plugin source folder (synthetic tests only)}"
test -f "$TURAN_BITWARDEN_TEST_DIR/plugin.py"
script_project_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$script_project_dir"
cargo build --offline
cargo test --offline
python3 -B -m unittest discover -s "$TURAN_BITWARDEN_TEST_DIR" -v
cargo test --offline native_ -- --ignored --test-threads=1
cargo test --offline plugin_scratch::tests::encrypted_round_trip -- --ignored --exact
cargo test --offline plugin_scratch::guardian_tests::guardian_cleans_up_after_host_sigkill -- --ignored --exact
cargo test --offline plugin_scratch::guardian_tests::dead_guardian_is_detected_and_parent_cleans_up -- --ignored --exact
cargo test --offline plugins::tests::secure_bitwarden_protocol_round_trip -- --ignored --exact
cargo test --offline plugins::tests::interactive_email_verification_round_trip -- --ignored --exact
cargo test --offline plugins::tests::interactive_email_verification_is_cancelled_by_lock -- --ignored --exact
