# Relay

One quiet switchboard for every channel and person.

Relay is a personal Android-first communications and contacts app built with:
- **Tauri v2** (Android target: `dk.madsbuch.relay`, debug suffix `.dev`)
- **Elm 0.19.1** frontend (`src/Main.elm`, `src/Ports.elm`)
- **Rust** backend (`src-tauri/`)
- **Diesel + SQLite** persistence with bundled `libsqlite3-sys` and embedded migrations

## Default SMS app

Relay can be the phone's default SMS app (Messages tab → **Make default**, or Android
Settings → Apps → Default apps → SMS app). It then receives texts (stored in Android's
SMS store, so other apps still see them), notifies per sender, sends texts, and opens
`sms:`/`smsto:` links from other apps. The Android components live in the plugin's
manifest: `src-tauri/crates/tauri-plugin-relay-phone/android/src/main/AndroidManifest.xml`.

Not supported yet: picture and group messages (MMS) and RCS chat. While Relay is the
default SMS app, an incoming MMS only produces a "not received" notification.

## Local Development

```bash
bun install
bun run build          # compile Elm + Vite bundle
bun run test           # run Rust & Diesel SQLite tests
bun run app            # launch desktop preview
```

### Android

```bash
export ANDROID_HOME="$HOME/Library/Android/sdk"
export NDK_HOME="$ANDROID_HOME/ndk/28.0.12674087"
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"

bun run android:init   # generates src-tauri/gen/android, patches release signing, generates icons
bun run android:dev    # run on connected device/emulator
bun run build:android  # build aarch64 release APK
```

### Release Signing

The permanent RSA-4096 release keystore lives in `../signing-keys/relay/` (never committed).
For a local signed release build, create `src-tauri/gen/android/keystore.properties` (gitignored):

```properties
keyAlias=relay
password=<password from ../signing-keys/relay/signing.json>
storeFile=/Users/madsbuch/personal-apps/signing-keys/relay/relay-release.jks
```

GitHub Actions reads `ANDROID_KEYSTORE`, `ANDROID_KEYSTORE_PASSWORD`, and `ANDROID_KEY_ALIAS` secrets to build and publish signed APKs to the `latest` prerelease.
