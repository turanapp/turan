#!/bin/sh
set -eu

usage() {
    cat <<'USAGE'
Usage: macos/release.sh --build-number NUMBER

Required environment variables:
  TURAN_DEVELOPER_ID     Exact Developer ID Application identity in the keychain
  TURAN_NOTARY_PROFILE   Keychain profile configured with notarytool store-credentials

Optional:
  TURAN_RELEASE_TARGET      aarch64-apple-darwin or x86_64-apple-darwin (default: Rust host)
  TURAN_SPARKLE_FEED_URL     HTTPS appcast URL
  TURAN_SPARKLE_PUBLIC_KEY   Sparkle EdDSA public key (set together with the feed URL)
  TURAN_SPARKLE_ARCHIVE      Local copy of the pinned Sparkle distribution archive
  TURAN_SPARKLE_DOWNLOAD_URL_PREFIX  HTTPS directory where the DMG will be published.
                                     Enables signed appcast generation.

The build number must be a positive integer larger than previous published builds.
Output: target/macos/releases/Turan-<version>-<build>-<architecture>.dmg
With appcast generation, both files go in target/macos/releases/<version>-<build>-<architecture>/.
USAGE
}

fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

if [ "${1:-}" = "--help" ] || [ "${1:-}" = "-h" ]; then
    usage
    exit 0
fi
if [ "$#" -ne 2 ] || [ "$1" != "--build-number" ]; then
    usage >&2
    exit 2
fi
build_number=$2
case "$build_number" in
    ""|0*|*[!0-9]*) fail "Build number must be a positive integer without leading zeros." ;;
esac

[ "$(uname -s)" = Darwin ] || fail "The release must be built on macOS."
case "${TURAN_DEVELOPER_ID:-}" in
    "Developer ID Application: "*) ;;
    *) fail "Set TURAN_DEVELOPER_ID to your Developer ID Application signing identity." ;;
esac
[ -n "${TURAN_NOTARY_PROFILE:-}" ] || fail "Set TURAN_NOTARY_PROFILE to your notarytool keychain profile."

sparkle_enabled=false
sparkle_feed=${TURAN_SPARKLE_FEED_URL:-}
sparkle_key=${TURAN_SPARKLE_PUBLIC_KEY:-}
sparkle_download_prefix=${TURAN_SPARKLE_DOWNLOAD_URL_PREFIX:-}
if [ -n "$sparkle_feed" ] || [ -n "$sparkle_key" ]; then
    case "$sparkle_feed" in
        *[[:space:]]*) fail "The Sparkle feed URL must not contain whitespace." ;;
        https://?*) ;;
        *) fail "Set TURAN_SPARKLE_FEED_URL to the HTTPS appcast URL." ;;
    esac
    sparkle_host=${sparkle_feed#https://}
    sparkle_host=${sparkle_host%%/*}
    case "$sparkle_host" in
        ""|*@*|*\?*|*\#*) fail "The Sparkle feed URL must contain a host and no credentials." ;;
    esac
    if ! printf '%s\n' "$sparkle_key" | /usr/bin/grep -Eq '^[A-Za-z0-9+/]{43}=$'; then
        fail "Set TURAN_SPARKLE_PUBLIC_KEY to the 32-byte base64 Sparkle public key."
    fi
    sparkle_enabled=true
fi

if [ -n "$sparkle_download_prefix" ]; then
    [ "$sparkle_enabled" = true ] || fail "Appcast generation requires the Sparkle feed URL and public key."
    case "$sparkle_download_prefix" in
        *[[:space:]\?#]*) fail "The Sparkle download URL prefix must be a plain HTTPS directory URL." ;;
        https://?*/) ;;
        *) fail "The Sparkle download URL prefix must start with https:// and end with /." ;;
    esac
    download_host=${sparkle_download_prefix#https://}
    download_host=${download_host%%/*}
    case "$download_host" in
        ""|*@*) fail "The Sparkle download URL prefix must contain a host and no credentials." ;;
    esac
fi

if ! /usr/bin/security find-identity -v -p codesigning |
    /usr/bin/grep -F -- "\"$TURAN_DEVELOPER_ID\"" >/dev/null; then
    fail "The requested Developer ID Application identity is unavailable in the keychain."
fi
/usr/bin/xcrun --find notarytool >/dev/null
/usr/bin/xcrun --find stapler >/dev/null

project_dir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$project_dir"

target=${TURAN_RELEASE_TARGET:-}
if [ -z "$target" ]; then
    target=$(rustc --version --verbose | awk '$1 == "host:" { print $2 }')
fi
case "$target" in
    aarch64-apple-darwin) arch=arm64 ;;
    x86_64-apple-darwin) arch=x86_64 ;;
    *) fail "Unsupported release target: $target." ;;
esac

metadata=$(cargo metadata --locked --no-deps --format-version 1)
package=$(printf '%s' "$metadata" | /usr/bin/plutil -extract packages.0.name raw -)
[ "$package" = turan ] || fail "Could not locate the Turan package in Cargo metadata."
version=$(printf '%s' "$metadata" | /usr/bin/plutil -extract packages.0.version raw -)
if ! printf '%s\n' "$version" | /usr/bin/grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'; then
    fail "Cargo.toml must specify a numeric major.minor.patch release version."
fi

target_dir="$project_dir/target"
output_dir="$target_dir/macos/releases"
filename="Turan-$version-$build_number-$arch.dmg"
appcast_name=
if [ -n "$sparkle_download_prefix" ]; then
    appcast_name="appcast-$arch.xml"
    [ "${sparkle_feed##*/}" = "$appcast_name" ] ||
        fail "The Sparkle feed URL for $arch must end in /$appcast_name."
    output_dir="$output_dir/$version-$build_number-$arch"
fi
output="$output_dir/$filename"
mkdir -p "$output_dir"
[ ! -e "$output" ] || fail "Release already exists: $output."
if [ -n "$appcast_name" ]; then
    [ ! -e "$output_dir/$appcast_name" ] || fail "Appcast already exists: $output_dir/$appcast_name."
fi

stage=$(mktemp -d "$output_dir/.release.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 1' HUP INT TERM
image_root="$stage/image"
app="$image_root/Turan.app"
info="$app/Contents/Info.plist"
dmg="$stage/$filename"

prepare_sparkle() {
    sparkle_version=2.10.1
    expected_sha256=1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27
    archive=${TURAN_SPARKLE_ARCHIVE:-}
    if [ -z "$archive" ]; then
        archive="$stage/Sparkle-$sparkle_version.tar.xz"
        url="https://github.com/sparkle-project/Sparkle/releases/download/$sparkle_version/Sparkle-$sparkle_version.tar.xz"
        /usr/bin/curl --fail --silent --show-error --location --retry 3 \
            --proto '=https' --proto-redir '=https' --output "$archive" "$url"
    fi
    digest=$(/usr/bin/shasum -a 256 < "$archive")
    [ "${digest%% *}" = "$expected_sha256" ] || fail "Sparkle archive checksum does not match."

    /usr/bin/tar -xf "$archive" -C "$stage" ./Sparkle.framework ./LICENSE
    if [ -n "$appcast_name" ]; then
        /usr/bin/tar -xf "$archive" -C "$stage" ./bin/generate_appcast ./bin/generate_keys
        keychain_public_key=$("$stage/bin/generate_keys" --account dev.turan.launcher -p) ||
            fail "Create the Turan Sparkle key in Keychain with generate_keys --account dev.turan.launcher."
        [ "$keychain_public_key" = "$sparkle_key" ] ||
            fail "TURAN_SPARKLE_PUBLIC_KEY does not match the Turan Sparkle key in Keychain."
    fi
}

embed_sparkle() {
    frameworks="$app/Contents/Frameworks"
    mkdir -p "$frameworks" "$app/Contents/Resources"
    mv "$stage/Sparkle.framework" "$frameworks/"
    install -m 644 "$stage/LICENSE" "$app/Contents/Resources/Sparkle-LICENSE.txt"

    framework="$frameworks/Sparkle.framework"
    sparkle_contents="$framework/Versions/Current"
    # Turan does not use the sandbox-only installer and downloader services.
    rm -rf -- "$sparkle_contents/XPCServices" "$framework/XPCServices"
    for item in "$sparkle_contents/Autoupdate" "$sparkle_contents/Updater.app" "$framework"; do
        /usr/bin/codesign --force --options runtime --timestamp --sign "$TURAN_DEVELOPER_ID" "$item"
    done

    /usr/bin/plutil -replace SUFeedURL -string "$sparkle_feed" "$info"
    /usr/bin/plutil -replace SUPublicEDKey -string "$sparkle_key" "$info"
    /usr/bin/plutil -replace SUVerifyUpdateBeforeExtraction -bool YES "$info"
    /usr/bin/plutil -replace SUEnableAutomaticChecks -bool YES "$info"
    /usr/bin/plutil -replace SUEnableSystemProfiling -bool NO "$info"
}

printf 'Building Turan %s (%s) for %s\n' "$version" "$build_number" "$arch"
set -- --locked --release --target "$target" --target-dir "$target_dir" --bin turan
if [ "$sparkle_enabled" = true ]; then
    prepare_sparkle
    set -- "$@" --features sparkle
fi
cargo build "$@"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$target_dir/$target/release/turan" "$app/Contents/MacOS/turan"
install -m 644 "$project_dir/macos/Info.plist" "$info"
install -m 644 "$project_dir/assets/icons/Turan.icns" "$app/Contents/Resources/Turan.icns"
/usr/bin/plutil -replace CFBundleShortVersionString -string "$version" "$info"
/usr/bin/plutil -replace CFBundleVersion -string "$build_number" "$info"
if [ "$sparkle_enabled" = true ]; then
    embed_sparkle
fi
/usr/bin/plutil -lint "$info"
bundle_id=$(/usr/bin/plutil -extract CFBundleIdentifier raw "$info")

/usr/bin/codesign --force --options runtime --timestamp \
    --entitlements "$project_dir/macos/Release.entitlements" --sign "$TURAN_DEVELOPER_ID" "$app"
/usr/bin/codesign --verify --deep --strict "$app"
ln -s /Applications "$image_root/Applications"
/usr/bin/hdiutil create -volname Turan -srcfolder "$image_root" -fs HFS+ -format UDZO "$dmg"
/usr/bin/codesign --timestamp --identifier "$bundle_id.dmg" --sign "$TURAN_DEVELOPER_ID" "$dmg"
/usr/bin/codesign --verify --strict "$dmg"

printf 'Submitting the signed DMG for notarization.\n'
report="$stage/notarization.json"
if /usr/bin/xcrun notarytool submit "$dmg" --keychain-profile "$TURAN_NOTARY_PROFILE" \
    --wait --output-format json >"$report"; then
    status=$(/usr/bin/plutil -extract status raw "$report" 2>/dev/null || :)
else
    status=
fi
if [ "$status" != Accepted ]; then
    cat "$report" >&2
    submission=$(/usr/bin/plutil -extract id raw "$report" 2>/dev/null || :)
    if [ -n "$submission" ]; then
        /usr/bin/xcrun notarytool log "$submission" --keychain-profile "$TURAN_NOTARY_PROFILE" >&2 || :
    fi
    fail "Apple did not accept the notarization submission."
fi

/usr/bin/xcrun stapler staple "$dmg"
/usr/bin/xcrun stapler validate "$dmg"
/usr/bin/codesign --verify --strict "$dmg"
/usr/bin/hdiutil verify "$dmg"

if [ -n "$appcast_name" ]; then
    printf 'Generating the signed Sparkle appcast.\n'
    mkdir "$stage/updates"
    ln "$dmg" "$stage/updates/$filename"
    "$stage/bin/generate_appcast" \
        --account dev.turan.launcher --download-url-prefix "$sparkle_download_prefix" \
        --maximum-deltas 0 -o "$stage/$appcast_name" "$stage/updates"
    enclosure="//*[local-name()='enclosure']"
    signature=$(/usr/bin/xmllint --xpath "string($enclosure/@*[local-name()='edSignature'])" "$stage/$appcast_name")
    url=$(/usr/bin/xmllint --xpath "string($enclosure/@url)" "$stage/$appcast_name")
    [ -n "$signature" ] && [ "$url" = "$sparkle_download_prefix$filename" ] ||
        fail "The appcast must contain an EdDSA-signed enclosure at the configured download URL."
fi

# Publish only the fully verified image and never overwrite an existing release.
ln "$dmg" "$output" || fail "Could not write the verified release to $output."
printf 'Release ready: %s\n' "$output"
if [ -n "$appcast_name" ]; then
    ln "$stage/$appcast_name" "$output_dir/$appcast_name" ||
        fail "Could not write the signed appcast to $output_dir/$appcast_name."
    printf 'Appcast ready: %s\n' "$output_dir/$appcast_name"
fi
