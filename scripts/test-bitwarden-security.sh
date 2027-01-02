#!/bin/sh
set -eu
: "${TURAN_BITWARDEN_TEST_DIR:?Set an absolute path to the bitwarden-plugin source folder (synthetic tests only)}"
test -f "$TURAN_BITWARDEN_TEST_DIR/Cargo.toml"
cargo build --offline --locked --manifest-path "$TURAN_BITWARDEN_TEST_DIR/Cargo.toml" --features synthetic-fixtures
cargo test --offline --locked --manifest-path "$TURAN_BITWARDEN_TEST_DIR/Cargo.toml" --features synthetic-fixtures
script_project_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$script_project_dir"
cargo build --offline
cargo test --offline
cargo test --offline native_ -- --ignored --test-threads=1
cargo test --offline plugin_scratch::tests::encrypted_round_trip -- --ignored --exact
cargo test --offline plugin_scratch::guardian_tests::guardian_cleans_up_after_host_sigkill -- --ignored --exact
cargo test --offline plugin_scratch::guardian_tests::dead_guardian_is_detected_and_parent_cleans_up -- --ignored --exact
cargo test --offline plugins::tests::secure_bitwarden_protocol_round_trip -- --ignored --exact
cargo test --offline plugins::tests::interactive_email_verification_round_trip -- --ignored --exact
cargo test --offline plugins::tests::interactive_email_verification_is_cancelled_by_lock -- --ignored --exact

cargo test --offline plugins::tests::rejected_device_token_is_removed_before_a_cancelled_verification -- --ignored --exact
cargo test --offline plugins::tests::cleanup_orphaned_native_fixture_records -- --ignored --exact
