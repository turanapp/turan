#!/bin/sh
set -eu

project_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

# Keep the old script entry point and the package-only build available.
case "${1:-}" in
    "")
        cd "$project_dir"
        exec cargo run
        ;;
    --build-only)
        cd "$project_dir"
        cargo build --target-dir target
        executable="$project_dir/target/debug/turan"
        build_only=true
        ;;
    *)
        executable=$1
        build_only=false
        shift
        # Cargo also uses the runner for tests and benchmarks.
        if [ "${executable##*/}" != turan ]; then
            exec "$executable" "$@"
        fi
        ;;
esac

app="$project_dir/target/macos/Turan.app"
info="$project_dir/macos/Info.plist"
app_info="$app/Contents/Info.plist"
icon="$project_dir/assets/icons/Turan.icns"
app_icon="$app/Contents/Resources/Turan.icns"
app_executable="$app/Contents/MacOS/turan"

# Signing can change the bundled Mach-O. Fingerprint Cargo's original instead.
build_stamp="$project_dir/target/macos/turan-build.sha256"
checksum=$(/usr/bin/shasum -a 256 "$executable")
fingerprint=${checksum%% *}
if ! cmp -s "$info" "$app_info" ||
   ! cmp -s "$icon" "$app_icon" ||
   [ ! -f "$build_stamp" ] ||
   [ "$(cat "$build_stamp")" != "$fingerprint" ] ||
   ! /usr/bin/codesign --verify --strict "$app" 2>/dev/null; then
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    # Replace the binary instead of overwriting the file mapped by a running app.
    copy=$(mktemp "$app/Contents/MacOS/.turan.XXXXXX")
    trap 'rm -f "$copy"' EXIT
    install -m 644 "$info" "$app_info"
    install -m 644 "$icon" "$app_icon"
    install -m 755 "$executable" "$copy"
    mv -f "$copy" "$app_executable"
    /usr/bin/codesign --force --sign - "$app"
    printf '%s\n' "$fingerprint" > "$build_stamp"
fi

if [ "$build_only" = true ]; then
    exit
fi

if [ "$#" -gt 0 ]; then
    exec /usr/bin/open -g -W "$app" --args "$@"
fi
exec /usr/bin/open -g -W "$app"
