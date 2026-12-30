#!/usr/bin/env bash
# The release archives of the app (kn-dev spec p8/02 R58): iOS (iPhone and iPad) and macOS, each
# with its Notification Service Extension, `CFBundleShortVersionString` the platform version and
# `CFBundleVersion` the build number. `.github/workflows/apple-release.yml` runs it; it needs
# KnUiCore.xcframework with every slice (`scripts/build-core.sh`). Usage, from anywhere:
#
#   kn-apple/scripts/archive.sh <YYYY.M.n> <build number> <output directory>
#
# Unsigned (the nightly dry run, and a developer's check): CODE_SIGNING_ALLOWED=NO and the CI
# bundle id; nothing is exported. Signed, with KN_ARCHIVE_SIGNED=1: the operator's KN_BUNDLE_ID,
# KN_DEVELOPMENT_TEAM and KN_ASSOCIATED_HOST (KN_APP_STORE_ID when listed) from the environment,
# automatic signing with the App Store Connect key at ASC_KEY_PATH (ASC_API_KEY_ID,
# ASC_API_ISSUER) and the signing certificate already in the default keychain, then
# `Kelta-iOS.ipa` and `Kelta-macOS.pkg` exported for App Store Connect. No operator value is ever
# written to a file in the repo (R55).
set -euo pipefail

if [[ $# -ne 3 ]]; then
  echo "usage: archive.sh <YYYY.M.n> <build number> <output directory>" >&2
  exit 2
fi
version="$1"
build="$2"
out="$3"
if [[ ! "$version" =~ ^[0-9]{4}\.[0-9]{1,2}\.[0-9]{1,4}$ ]]; then
  echo "archive: the version must be YYYY.M.n, the platform release's (got '$version')" >&2
  exit 2
fi
if [[ ! "$build" =~ ^[1-9][0-9]{0,8}$ ]]; then
  echo "archive: the build number must be a positive integer (got '$build')" >&2
  exit 2
fi

apple="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
cd "$apple"

signed="${KN_ARCHIVE_SIGNED:-0}"
settings=(MARKETING_VERSION="$version" CURRENT_PROJECT_VERSION="$build")
auth=()
if [[ "$signed" == "1" ]]; then
  for name in KN_BUNDLE_ID KN_DEVELOPMENT_TEAM KN_ASSOCIATED_HOST ASC_KEY_PATH ASC_API_KEY_ID ASC_API_ISSUER; do
    if [[ -z "${!name:-}" ]]; then
      echo "archive: a signed archive needs $name" >&2
      exit 2
    fi
  done
  settings+=(KN_BUNDLE_ID="$KN_BUNDLE_ID" KN_DEVELOPMENT_TEAM="$KN_DEVELOPMENT_TEAM"
    KN_ASSOCIATED_HOST="$KN_ASSOCIATED_HOST" KN_APP_STORE_ID="${KN_APP_STORE_ID:-}")
  auth=(-allowProvisioningUpdates -authenticationKeyPath "$ASC_KEY_PATH"
    -authenticationKeyID "$ASC_API_KEY_ID" -authenticationKeyIssuerID "$ASC_API_ISSUER")
else
  settings+=(CODE_SIGNING_ALLOWED=NO KN_BUNDLE_ID=test.kn-apple.unsigned)
fi

for platform in iOS macOS; do
  archive="$out/Kelta-$platform.xcarchive"
  rm -rf "$archive"
  xcodebuild -project Kelta.xcodeproj -scheme Kelta -configuration Release \
    -destination "generic/platform=$platform" -archivePath "$archive" \
    -derivedDataPath "$out/dd" ${auth[@]+"${auth[@]}"} "${settings[@]}" archive -quiet

  if [[ "$platform" == "iOS" ]]; then
    app="$archive/Products/Applications/Kelta.app"
    plist="$app/Info.plist"
    extension="$app/PlugIns/KeltaNotificationService.appex"
  else
    app="$archive/Products/Applications/Kelta.app"
    plist="$app/Contents/Info.plist"
    extension="$app/Contents/PlugIns/KeltaNotificationServiceMac.appex"
  fi
  shown="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist")"
  number="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$plist")"
  if [[ "$shown" != "$version" || "$number" != "$build" ]]; then
    echo "archive: $platform carries $shown ($number), not $version ($build)" >&2
    exit 1
  fi
  if [[ ! -d "$extension" ]]; then
    echo "archive: $platform does not embed the Notification Service Extension" >&2
    exit 1
  fi
  echo "archive: $platform $version ($build) at $archive"
done

if [[ "$signed" != "1" ]]; then
  exit 0
fi

# App Store Connect exports (R58). The team comes from the environment, never a file in the repo.
options="$out/ExportOptions.plist"
cat >"$options" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key><string>app-store-connect</string>
  <key>destination</key><string>export</string>
  <key>signingStyle</key><string>automatic</string>
  <key>teamID</key><string>${KN_DEVELOPMENT_TEAM}</string>
  <key>uploadSymbols</key><true/>
</dict>
</plist>
PLIST
for platform in iOS macOS; do
  xcodebuild -exportArchive -archivePath "$out/Kelta-$platform.xcarchive" \
    -exportOptionsPlist "$options" -exportPath "$out/export-$platform" ${auth[@]+"${auth[@]}"} -quiet
done
mv "$out"/export-iOS/*.ipa "$out/Kelta-iOS.ipa"
mv "$out"/export-macOS/*.pkg "$out/Kelta-macOS.pkg"
echo "archive: exported $out/Kelta-iOS.ipa and $out/Kelta-macOS.pkg"
