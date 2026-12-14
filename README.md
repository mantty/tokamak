# tokamak

**tokamak** is a Cloudflare Worker compatible runtime for building cross-platform apps.

Create Android, iOS, macOS, Windows, and native web applications from a single codebase using full-stack JS frameworks.

> tokamak is in early alpha. Expect breaking changes.

## Install

Add the `tok` CLI to your project:

```sh
npm install --save-dev @tokamakdev/tok
```

With pnpm, use `pnpm add -D @tokamakdev/tok`. Run it with `npx tok`
(`pnpm exec tok`) or from a `package.json` script; the examples in this README
write `tok`. `tok version` prints the installed version.

The package installs the `tok` binary for your machine and the platform packs
it can build. Platform packs contain the tokamak runtime and native shell for
one target:

| Machine | Platform packs |
| --- | --- |
| macOS, Apple silicon | `android-arm64`, `ios-arm64`, `ios-simulator-arm64`, `macos-arm64` |
| macOS, Intel | `android-arm64`, `ios-arm64`, `ios-simulator-x64`, `macos-x64` |
| Windows x64 | `android-arm64`, `windows-x64` |
| Linux x64 | `android-arm64` |

Each platform pack is an optional dependency named
`@tokamakdev/platform-<target>`, so an install that omits optional
dependencies (`--omit=optional`, `--no-optional`) leaves them out.

### Installer script

Apps add `@tokamakdev/tok` for the Vite plugin. The installer script is
another way to get `tok` and every platform pack, for your user account. On
macOS, Linux, or WSL:

```sh
curl -fsSL https://raw.githubusercontent.com/mantty/tokamak/main/scripts/install.sh | bash
```

On Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/mantty/tokamak/main/scripts/install.ps1 | iex
```

The installer downloads the newest published release, including pre-releases,
and installs the CLI and every platform pack under `~/.local`. It prints the PATH
change when `~/.local/bin` is not already available.
It optionally uses `GH_TOKEN` or `GITHUB_TOKEN` to authenticate the GitHub
release lookup, and otherwise keeps using the unauthenticated lookup.

### Platform pack lookup

`tok` uses the first of:

1. the directory passed with `--platform-pack`;
2. `TOKAMAK_PLATFORM_PACK_PATH`, a list of directories that each contain
   `<target>/platform-pack.json`, separated by `:` (`;` on Windows);
3. `platform-packs` directories installed alongside the `tok` executable;
4. `~/.local/share/tokamak/platform-packs`, where the installer places them.

When `tok` runs from the npm package, its launcher sets
`TOKAMAK_PLATFORM_PACK_PATH` to the platform packs installed with it, unless
the variable is already set.

### Platform toolchains

tokamak doesn't add any external dependencies, but you will need the toolchain for any platforms you wish to build for:

| Platform | Requirements |
| --- | --- |
| macOS and iOS | macOS with Xcode; physical iOS devices must be registered for development in Xcode |
| Android | Android SDK 36 and NDK, Java 17, Gradle, and Bash |
| Windows | 64-bit Windows with Visual Studio or Visual Studio Build Tools, with the "Desktop development with C++" workload |

## AI assistant plugin

This repository includes a repo-installable, skill-only plugin for Codex and
Claude Code. See [the plugin README](ai/plugin/README.md) for installation and
testing instructions.

## Build an application

We do not (currently) support all Cloudflare bindings to additional services they offer, but by and large a basic fullstack web-app written for Cloudflare workers is all you need to build a native app.

tokamak packages the Worker that Vite and Cloudflare's Vite plugin
(`@cloudflare/vite-plugin`) build for Cloudflare. Frameworks whose Worker that
plugin builds are supported: React Router, TanStack Start, Astro 6 and later,
RedwoodSDK, Vike, Next.js through vinext, React and Vue apps, and plain
Workers, including Hono, with a `vite.config.ts`. SvelteKit, Nuxt, Analog,
Solid (Nitro), Qwik, Angular and Next.js through OpenNext are not supported.

Use tokamak's Vite integration. Its options are the app's
[configuration](#configuration):

```ts
// vite.config.ts
import { tokamak } from "@tokamakdev/tok/vite";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [tokamak({ name: "My App", version: "1.0.0" })],
});
```

The integration includes Cloudflare's Vite plugin. Pass its options as the
second argument to `tokamak()`.

In Astro, use `tokamak()` from `@tokamakdev/tok/astro` as the `adapter` in
`astro.config.mjs`. Its second argument accepts the Cloudflare adapter's
options. Web builds use the ordinary Cloudflare integration. When `tok` runs
the build or development command, `src/tokamak.ts` becomes a separate native
worker.

`tok build` runs the project's build command with the plugin active: the
command given with `--build` or `TOKAMAK_BUILD`, or else the `package.json`
build script with pnpm, Yarn, or npm based on the project's lockfile. It then
packages the Worker the build generated, which it finds as Wrangler does,
through `.wrangler/deploy/config.json`, and writes the native bundle under
`build/<platform>`.

```sh
tok build macos --project ./my-app
```

`--skip-project-build` packages the output of the previous `tok build` without
building the project again. The generated configuration is the only Wrangler
configuration `tok build` reads, so it takes no `--wrangler` or `--env` option.

Platforms are `android`, `ios`, `ios-simulator`, `macos`, and `windows`.
Multiple platforms can be comma-separated, for example `macos,android`.

### Wrangler environments and build reuse

The build chooses a Wrangler environment as it does for Cloudflare: with
`CLOUDFLARE_ENV` set, Cloudflare's plugin applies that environment to the
configuration it generates, including its `vars`. Named vars do not inherit
top-level vars. Values can be strings or JSON.

```jsonc
{
  "name": "my-app",
  "main": "src/index.ts",
  "vars": { "API_URL": "https://api.example.com" },
  "env": {
    "test": { "vars": { "API_URL": "https://test-api.example.com", "OPTIONS": { "preview": true } } },
    "production": { "vars": { "API_URL": "https://api.example.com" } }
  }
}
```

```sh
CLOUDFLARE_ENV=test tok build ios
CLOUDFLARE_ENV=production tok build ios
```

Never put secrets in packaged `vars`.

Built apps also set `TOKAMAK_RUNTIME` to `"true"` in the Worker's `env` and
`process.env`.

`build/` holds output and reusable build data; `--build-dir PATH` moves both.
An empty or stale cache builds normally. Changing only vars on Apple updates
the bundled environment file and re-signs without recompiling the shell.
Changing only the Apple build number rewrites the plist and re-signs likewise.

GitHub Actions: use these steps in both a merge build and a later promotion
workflow on the default branch. Promotion takes the tested commit as a
`workflow_dispatch` input named `sha` and sets `CLOUDFLARE_ENV` to `production`
in the final step.

```yaml
- uses: actions/checkout@v6
  with:
    ref: ${{ inputs.sha || github.sha }}
- uses: actions/cache@v4
  with:
    path: build/
    key: tokamak-ios-${{ runner.os }}-${{ inputs.sha || github.sha }}
- run: tok build ios
  env:
    CLOUDFLARE_ENV: test
```

Install `tok` and project dependencies before the build step; upload the signed
output separately.

### Worker modules

tokamak packages the Worker's modules as `wrangler deploy` does for the
configuration the build generated: the Worker's main module and the files in
its directory that the configuration's module rules, then Wrangler's default
rules, match. ES modules are compiled to bytecode. As on Cloudflare, `Text`
modules (`.txt`, `.html` and `.sql` by default) import as strings and `Data`
modules (`.bin`) as `ArrayBuffer`s; both are also files under `/bundle` for
`node:fs`. A `CompiledWasm` (`.wasm`) or `CommonJS` module fails the build:
the runtime has no WebAssembly and loads only ES modules.

### Storage

A packaged app's Worker gets KV, D1 and R2 bindings backed by storage on the
device. Declare them in the Wrangler configuration as for Cloudflare; the
Worker uses the same APIs, so the code deploys to Cloudflare unchanged. The
data stays on the device and is not synced with the Cloudflare resources the
bindings name. `tok build` warns about other bindings, such as Durable Objects
or Queues, which the packaged app does not provide.

```jsonc
// wrangler.jsonc
{
  "kv_namespaces": [{ "binding": "SETTINGS", "id": "0f2ac74b498b48028cb68387c421e279" }],
  "d1_databases": [{ "binding": "DB", "database_name": "app", "database_id": "…" }],
  "r2_buckets": [{ "binding": "FILES", "bucket_name": "app-files" }]
}
```

The `bindings` option of `tokamak()` holds tokamak's own settings for these
bindings. It is optional, and a binding without an entry has the defaults:

```ts
// vite.config.ts
tokamak({
  bindings: {
    DB: { type: "d1", backup: "excluded" },
  },
});
```

Each key of `bindings` is the name of a Wrangler binding, and `type` is that
binding's type: `kv`, `d1` or `r2`. `tok build` fails when the binding of that
name has another type. `backup` says whether
[device backups](#where-data-lives) include the binding's store: `included`,
the default, or `excluded`. An entry can also name a binding a framework adds,
such as the `SESSION` KV binding Astro's Cloudflare adapter adds for sessions.

| Binding | Worker API | Device store |
| --- | --- | --- |
| `kv_namespaces` | `KVNamespace` | A SQLite database per namespace |
| `d1_databases` | `D1Database` | A SQLite database per database |
| `r2_buckets` | `R2Bucket` | A file per object, with metadata in a SQLite database per bucket |

- A binding's store is created empty the first time the Worker uses it. The
  store is identified by the resource the binding names, `id` for KV,
  `database_id` for D1 and `bucket_name` for R2, or by the binding name when
  there is none. `tok build`
  rejects an identifier that is not a safe file name.
- When the app starts, it deletes the stores no binding names, so removing a
  binding, or pointing it at another resource, removes its data from the device.
- A write whose promise resolves is on disk, and reads see every completed
  write. Requests use a store concurrently, and storage work runs off the
  JavaScript thread.
- Each item's limits are Cloudflare's, so an item that fits on the device fits
  on Cloudflare. Account limits do not apply.
- `tok build` links storage, and SQLite with it, into the app only when the
  Wrangler configuration declares a storage binding. An app without one is
  about 1 MB smaller.

#### KV

`get` (with `text`, `json`, `arrayBuffer` and `stream`, and for up to 100 keys
at once), `getWithMetadata`, `put` (with strings, `ArrayBuffer`s, views and
`ReadableStream`s, `expiration`, `expirationTtl` and `metadata`), `delete` and
`list` behave as local KV does, including their errors. `list` returns keys in
order. An expired key reads as missing and is left out of `list`. `cacheTtl` is
accepted and has no effect.

#### D1

D1 behaves as local D1 does: the same SQLite version and features, the same
refusals (such as `BEGIN`, `ATTACH`, temporary tables and names beginning
`_cf_`), and the same results, errors and metadata. `batch()` runs in one
transaction and `dump()` rejects.

`tok build` packages each database's migrations, found as
`wrangler d1 migrations apply` finds them: `migrations_dir` (default
`migrations`, relative to the Wrangler configuration that declares it) and
`migrations_pattern`. The first query in each app launch applies the migrations
not yet recorded in `migrations_table` (default `d1_migrations`), in order, each
in its own transaction. A failed migration rolls back, and queries on its
binding reject with its error until a later launch applies it.

#### R2

`head`, `get` (with `range` and `onlyIf`, as options or headers), `put`, `delete`
(of one key or many), `list` (with `prefix`, `delimiter`, `cursor`,
`startAfter`, `limit` and `include`) and multipart uploads behave as local R2
does, including their errors. Objects carry R2's etags, checksums and HTTP
metadata, and bodies stream from and to disk. `put` verifies a checksum it is
given, and a failed `onlyIf` returns `null` from `put` and the object without
its body from `get`.

Three behaviours follow Cloudflare where local R2 differs: objects have a
`storageClass`, `Standard` unless `put` sets one; `list` returns
`httpMetadata` and `customMetadata` only when `include` asks for them; and
metadata limits apply to multipart uploads. Customer-provided encryption keys
(`ssecKey`) are rejected, since device storage is encrypted by the operating
system.

As on Cloudflare, a `ReadableStream` written to R2 must have a known length:
a request or response body, or the readable side of a `FixedLengthStream`.

A replaced object reads as either its old or its new version, never a mixture.
Parts of multipart uploads in progress are kept with the runtime's temporary
state, outside backups. If the system removes a part, `complete` fails with
R2's missing-part error.

#### Where data lives

Stores are in the app's private data directory, in one of two directories by
their `backup` value:

| Platform | `included` | `excluded` |
| --- | --- | --- |
| iOS, macOS | `Application Support/<bundle identifier>/tokamak/storage` | `Application Support/<bundle identifier>/tokamak/storage-excluded`, which the app excludes from backups |
| Android | The app's files directory, `tokamak/storage` | The app's no-backup files directory, `tokamak/storage` |
| Windows | `%LOCALAPPDATA%\<app>\tokamak\storage` | `%LOCALAPPDATA%\<app>\tokamak\storage-excluded` |

Uninstalling the app removes them. Device backups include the `included`
stores: iOS and macOS back up Application Support, and Android's Auto Backup
includes the files directory unless the app's `android.manifest` file opts out.
Auto Backup stops backing up an app whose data exceeds 25 MB. An `excluded`
store stays on the device, so it is empty after the app is restored from a
backup. On Windows the value only selects the directory.

Bindings that name the same store need the same `backup` value. Changing a
store's value does not move its data: the app starts with an empty store in the
other directory and deletes the old one.

`tok dev` runs the Worker in the framework's development server, where Wrangler
provides these bindings from the project's `.wrangler/state`, so development
data stays on the development machine.

### Configuration

The app's tokamak configuration is the options of the tokamak Vite plugin:

```ts
// vite.config.ts
tokamak({
  // Defaults for every platform
  name: "My App",
  identifier: "com.example.myapp",
  icon: "assets/icons/AppIcon.icon",
  version: "1.0.0",

  // Settings for storage bindings, by Wrangler binding name
  bindings: {
    CACHE: { type: "kv", backup: "excluded" },
  },

  // Platform overrides and platform-pack settings
  ios: {
    name: "Myapp Pro",
    identifier: "com.example.myapp.ios",
    plist: "native/Info.plist",
  },
  android: {
    icon: "assets/icons/android",
  },
  windows: {
    icon: "assets/icons/windows/AppIcon.ico",
  },
});
```

The top-level keys are `name`, `identifier`, `icon`, `version`, and the
[splash screen](#splash-screen) keys, which are defaults for every platform,
[`bindings`](#storage), and `module`. Another top-level object holds a plugin's settings, by plugin ID,
such as `notifications: { sounds: "sounds" }`; other top-level keys are
rejected. A plugin ID is a camel-case identifier, such as `secureStorage`.
A platform object (`android`, `ios`, `macos`, `windows`) overrides `name`,
`identifier`, `icon`, or a splash screen key for that platform, and its other
keys are settings for that platform's pack. `version` is top-level only. `ios` covers iOS devices
and simulators. Relative paths are relative to the Vite root, which is the
project directory unless the Vite config sets `root`.

The Vite config is code, so a shared base and per-environment variants are
ordinary imports and conditions, and there is no `include` key and no
`tokamak.jsonc`. `Config` from `@tokamakdev/tok` types the configuration:

```ts
import type { Config } from "@tokamakdev/tok";

const base: Config = { identifier: "com.example.myapp", version: "1.0.0" };

tokamak({ ...base, name: process.env.APP_NAME ?? "My App" });
```

In tokamak builds and development, `module` names the entrypoint of the
[Tokamak worker](#native-plugins), relative to the Vite root: the second
Worker, beside the app's, that alone reaches native code and receives
[events](#events). It defaults to `src/tokamak.ts`, then `src/tokamak.js`, when
one exists; a `module` that does not exist fails the build. Default-export a
`TokamakEntrypoint` subclass, from `@tokamakdev/tok`, from this module and run
`wrangler types` to generate the project's Workers declarations. Keep its
top-level code cheap and safe: build tooling evaluates Worker exports too.
Builds for Cloudflare and the web do not include it. tokamak builds and serves
these two Workers only: `auxiliaryWorkers` in Cloudflare's plugin options fail
`tok build` and `tok dev`, and Cloudflare builds keep them.

Every value is optional. Names retain their spelling and capitalization for
display. Tokamak derives a lower-case ASCII slug for bundle filenames,
application IDs, and `tokamak.local` hosts, so `My App` becomes `my-app`. If a
platform has no configured name, the Wrangler Worker name is used as both name
and slug, so it must already be a slug: lowercase letters and digits joined by
single hyphens, at most 63 characters. Set a name for Worker names that are
not. The slug is also used to derive an identifier when no identifier is
configured.
Identifiers are used as the Apple bundle identifier and Android application ID.

Icons are platform-specific formats: an Apple Icon Composer `.icon` package
for iOS and macOS, a `res` directory for Android, and an `.ico` file for
Windows. A top-level `icon` therefore only suits platforms that share a format,
so pair a default `.icon` package with `android` and `windows` overrides.

The `version` value is required for `tok build`. Development builds keep their
existing native default when no version is supplied. Apple builds use it for
`CFBundleShortVersionString` and, by default, `CFBundleVersion`; Android uses
it as `versionName`.

### Settings

Every setting can be given as a command-line option, an environment variable,
or a configuration key. A setting has the same name in each:

| Setting | Option | Environment variable | Configuration |
|---|---|---|---|
| Top-level | `--version` | `TOKAMAK_VERSION` | `version` |
| Platform | `--ios-plist` | `TOKAMAK_IOS_PLIST` | `ios.plist` |
| Plugin | `--notifications-sounds` | `TOKAMAK_NOTIFICATIONS_SOUNDS` | `notifications.sounds` |
| Plugin, one platform | `--notifications-ios-sounds` | `TOKAMAK_NOTIFICATIONS_IOS_SOUNDS` | `notifications.ios.sounds` |

An option and an environment variable name a plugin by the words of its ID: a
setting of `deviceTools` is `--device-tools-<key>` and
`TOKAMAK_DEVICE_TOOLS_<KEY>`.

An option takes precedence over an environment variable, which takes precedence
over the configuration. Within each source, a platform's own value takes
precedence over a top-level one, so `--ios-identifier` overrides
`--identifier`.

- **Top-level settings:** `name`, `identifier`, `icon`, `version`, and the
  splash screen keys. The project build command is an option and environment
  variable only: `--build` or `TOKAMAK_BUILD`, for `tok build`.
- **Platform settings:** `name`, `identifier`, `icon`, and the splash screen
  keys for each platform, which tokamak validates, plus the settings that
  platform's pack declares.
  `tok build <platform> --help` and `tok dev <platform> --help` list them. A
  setting the pack does not declare is an error for the platform being built;
  settings for other platforms are ignored.
- **Plugin settings:** the settings each plugin declares, under its ID, for
  every platform or one. The plugin checks their values when the app builds,
  and `tok build <platform> --help` lists them. A setting no plugin declares is
  an error.
- **Values:** option and environment values are strings. Configuration values
  may be strings, numbers, or booleans.
- **Relative paths:** paths in options and environment variables are relative
  to the current directory. Paths in the configuration are relative to the
  Vite root.

The platform packs accept these settings:

| Setting | Platforms | Value |
|---|---|---|
| `build-number` | `ios`, `macos` | `CFBundleVersion`: one to three period-separated integers; defaults to the app version |
| `plist` | `ios`, `macos` | Application plist layered over generated values |
| `privacy-manifest` | `ios`, `macos` | `PrivacyInfo.xcprivacy` whose entries are added to the generated privacy manifest |
| `entitlements` | `ios`, `macos` | Entitlements plist layered over the provisioning profile's entitlements |
| `team-id` | `ios`, `macos` | Apple Development team for signing |
| `signing-identity` | `ios` | Identity SHA-1 for manual signing |
| `provisioning-profile` | `ios` | Provisioning profile for manual signing |
| `manifest` | `android` | Partial `AndroidManifest.xml` merged over the generated manifest |
| `keystore` | `android` | Keystore that signs release builds |
| `keystore-password` | `android` | Password of the keystore |
| `key-alias` | `android` | Alias of the signing key in the keystore |
| `key-password` | `android` | Password of the signing key; defaults to the keystore password |

```sh
tok build ios --ios-build-number 5
TOKAMAK_MACOS_PLIST=native/Info.plist tok build macos
```

The application plist may be XML or binary and must have a dictionary at its
root. Tokamak layers its generated application values first, then icon values,
each plugin's plist, and finally the application plist:

- A plugin's plist merges onto the layers before it. Dictionaries merge by key,
  and arrays merge as a union, so two plugins can each add a
  `UIBackgroundModes` value. A different value at the same key path fails the
  build, naming the key path and both sources, unless the application plist
  sets that key path.
- The application plist overlays everything: dictionaries merge, and any other
  value, including an array, replaces. Its values therefore take precedence
  over all other values, including the SDK, platform, and Xcode provenance keys
  Apple platform packs generate from the active toolchain.

The entitlements file is a plist with a dictionary root. Signing uses the
provisioning profile's entitlements overlaid with the file's, with the plist
overlay rules. Each declared entitlement must be one the profile permits: the
same value, `*`, or a prefix wildcard such as `TEAMID.*`. Automatic signing
selects a profile that permits every declared entitlement and asks Xcode to
provision one when none does, which enables the matching capabilities on the
App ID. Manual signing fails when the profile does not permit one. The
`aps-environment` entitlements take the profile's value. The application
identifier is the app's own, and so is its only keychain access group unless
the file declares `keychain-access-groups`, so apps of one team do not share
keychain items. Builds made with tok 0.1.1-beta.87 or earlier used the
profile's `TEAMID.*` group, which all of a team's apps built that way share; an
app that stored keychain items in it declares its own group first and
`TEAMID.*` second to keep them. iOS Simulator builds
embed the declared entitlements in the executable. macOS builds without a team
are signed with the file as given, and fail when it declares an entitlement
only a provisioning profile can authorise.

Each Apple build has a privacy manifest, `PrivacyInfo.xcprivacy`. Tokamak
generates it from the required reason APIs its runtime calls (file metadata,
and the file system checks of its SQLite), each plugin's privacy manifest,
which a plugin's manifest names as `privacy-manifest` beside `plist`, and the
app's `privacy-manifest` file. The collected data types, the tracking domains
and each API category's reasons are combined, and tracking is on when any of
them declares it. Tokamak and its plugins declare no collected data, so the
app's file declares the data the app collects; it needs no entries for the
APIs that tokamak and the plugins call.

The Android manifest is a partial `AndroidManifest.xml`:

```xml
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    xmlns:tools="http://schemas.android.com/tools">
  <uses-permission android:name="android.permission.CAMERA" />
  <application android:allowBackup="false" />
</manifest>
```

The Android Gradle Plugin's manifest merger combines it with the generated
manifest and each plugin's own manifest, which declares the plugin's
permissions. The application manifest has the highest priority:

- Elements are combined by key, for example `<uses-permission>` by
  `android:name`. An element declared in both files appears once.
- An attribute the generated manifest does not set is added.
- An attribute the generated manifest sets to a different value fails the
  build, and the merger's error names the attribute. Adding
  `tools:replace="android:<attribute>"` to the element in the application
  manifest replaces the generated value.
- `tools:node="remove"` on an element in the application manifest removes it
  from the merged manifest, including a permission a plugin declares.

Each icon platform entry is optional. If the Tokamak configuration or a
platform entry is absent, that platform keeps its existing icon behavior.

- `android` points to the contents of an Android `res` directory. It should
  contain launcher resources such as `mipmap-*/ic_launcher`.
- `ios` points to an Apple Icon Composer `.icon` package. It is used for both
  iOS devices and iOS simulators.
- `macos` points to an Apple Icon Composer `.icon` package. The same package
  can be used for both iOS and macOS, or each platform can use its own package.
- `windows` points to an `.ico` file. It is copied beside the packaged
  executable and used for the Windows window and taskbar icon.

The Apple `.icon` package must be created by Icon Composer and kept as a
package directory; do not point to a flattened export. Apple builds compile
the package into the platform bundle. Invalid paths or platform formats fail
the native build.

### Splash screen

A splash screen shows an image centred on a background colour from launch
until the app's first page has loaded:

```ts
tokamak({
  "splash-image": "assets/splash.png",
  "splash-image-dark": "assets/splash-dark.gif",
  "splash-width": 120,
  "splash-background": "#0B1220",
  "splash-background-dark": "#000000",
});
```

| Key | Value | Default |
|---|---|---|
| `splash-image` | PNG, JPEG, or GIF file | none |
| `splash-image-dark` | The image in dark mode | `splash-image` |
| `splash-width` | The image's width in points (Apple), dp (Android), or device-independent pixels (Windows); its height follows the image's aspect ratio | `100` |
| `splash-background` | `#RRGGBB` colour around the image | `#FFFFFF` |
| `splash-background-dark` | The colour in dark mode | `splash-background` |

An app has a splash screen when it sets an image or a background. Like `icon`,
each key is a default for every platform at the top level and an override in a
platform object, and is also an option and environment variable, such as
`--splash-image` and `TOKAMAK_IOS_SPLASH_BACKGROUND`.

- tokamak checks that each image is a PNG, JPEG, or GIF file whose name ends
  in an extension of its format: `.png`, `.jpg` or `.jpeg`, or `.gif`. A GIF
  animates with the frame delays and loop count stored in the file.
- The light or dark values are chosen from the system's appearance when the
  app opens.
- The splash screen shows until the first page finishes loading or fails to
  load. Later navigations do not show it. The page loads behind it as a
  visible page. Touches and clicks do not reach the page, and screen readers
  skip the splash screen.
- iOS's launch screen and the system splash screen of Android 12 and later
  show the background colour without the image until the app draws its splash
  screen. iOS caches launch screens, so a changed colour may not show until
  the app is deleted and the device restarted.

### Android Back

Back on Android is the browser's back: the WebView goes back in the page's
history, and the page gets `popstate` and the Navigation API's `navigate`
event, as it would in a browser. With nothing to go back to, Android moves the
app to the background. A menu, sheet or dialog that Back should close adds a
history entry when it opens and closes on `popstate`:

```ts
function openMenu() {
  history.pushState({ menu: true }, "");
  menu.show();
}
addEventListener("popstate", () => menu.close());
```

Add the entry in response to the user's tap or key press: the WebView skips
entries a page adds without one, as Chrome does.

If the page's renderer crashes or is killed, the app opens the page again in a
new window. After more than three such losses in a minute it closes the window
instead.

### Signing

Physical iOS builds use automatic development signing by default. Tokamak
selects an available Apple Development team automatically. If the choice is
ambiguous, it lists the team names from the signing certificates and their
IDs. Choose the team that owns your app and set it as `ios.team-id`, with
`TOKAMAK_IOS_TEAM_ID`, or for a single command:

```sh
tok dev DEVICE_ID --ios-team-id YOUR_TEAM_ID -- pnpm dev
tok build ios --ios-team-id YOUR_TEAM_ID
```

Tokamak selects the signing identity and provisioning profile for that team,
asking Xcode to provision the app when needed. No manual signing settings
are required. If a certificate has no team name, the list identifies its
signing identity instead and marks the team name as unavailable. Provisioning
needs the Mac unlocked: while its screen is locked, Xcode cannot read its
accounts and removes them, so Tokamak stops with an error instead. `tok dev`
installs the app on a locked device and launches it once the device is
unlocked.

For **manual signing**, provide both the identity and its matching profile.
List locally installed iOS signing assets on macOS with:

```sh
tok certs
```

This read-only command, which the `ios-arm64` platform pack provides, lists
identity names and SHA-1 selectors, plus profile names, paths, team IDs, app
identifiers, expiration dates, and matching installed identities. It includes
development and distribution profiles; matching means the identity's
certificate is included in the profile, not that the pair is valid for every
app or device. It does not create or import signing assets.

Use the identity's SHA-1 and the profile's path:

```sh
tok build ios \
  --ios-signing-identity IDENTITY_SHA1 \
  --ios-provisioning-profile /path/to/profile.mobileprovision
```

An explicit team and the manual pair are mutually exclusive. Providing both
produces an error explaining the two choices. The Apple platform pack owns the
signing and provisioning selection.

Both `tok dev` and `tok build ios` use these settings; the latter provisions
for a generic iOS device and does not require a device ID. iOS Simulator
builds do not require provisioning.

macOS builds are ad-hoc signed unless `macos.team-id` is set:

```sh
tok build macos --macos-team-id YOUR_TEAM_ID
```

Tokamak then signs with an Apple Development identity and a macOS development
profile for that team that includes this Mac, asking Xcode to register the Mac
and provision the app when no installed profile matches. Team-signed builds can
use the data protection keychain, which `@tokamakdev/plugin-secure-storage`
requires on macOS. They run only on Macs registered to the team. Distribution
signing (Developer ID, the hardened runtime, and notarisation) is not covered.

## Development

tokamak supports dev mode with HMR via Vite and Cloudflare's Vite plugin, proxying to a device for native capabilities.
Dev mode is significantly less performant than a real build, but provides an excellent local dev loop.

To list available local devices, simulators, and emulators for dev mode:

```sh
tok devices
```

Pass a device selector and the framework's development command to `tok dev`:

```sh
tok dev macos --project ./my-app -- pnpm dev
```

The tokamak Vite plugin reports the development server's address, the
configuration, and the Worker name to `tok dev`, which waits up to a minute for
them, then builds the development app and proxies it to that address, so
`tok dev` takes no `--server` option. The plugin reads the Worker name with
Wrangler from `wrangler.jsonc`, `wrangler.json` or `wrangler.toml` in the Vite
root, in the `CLOUDFLARE_ENV` environment.

When the development server restarts, as Vite does when its config changes,
`tok dev` follows it to its new address. The configuration and other native
settings apply to the app when `tok dev` restarts; `tok dev` says when the
configuration changes.

`tok dev` requires Vite's own dev server. In middleware mode, Vite has no
address to report, so `tok dev` stops. When Vite serves HTTPS, as with
`@vitejs/plugin-basic-ssl`, the plugin reports the certificate in
`server.https.cert`, and `tok dev` trusts only that certificate.

The development app links the runtime's development code, which forwards its
requests and events to the development server, and runs the development
Worker's plugin calls on the device. Apps built with `tok build` leave it out.

## Events

The Tokamak worker receives native events as handlers: arrow functions its
class holds, which tokamak calls, each with an event's data. The app's
lifecycle handlers are properties of the class. Each plugin's handlers are in
one property, `_` followed by the plugin's id, typed by the plugin:

```ts
// src/tokamak.ts
import { TokamakEntrypoint, type StartEvent } from "@tokamakdev/tok";
import { notifications, type NotificationsHandlers } from "@tokamakdev/plugin-notifications";

export default class Native extends TokamakEntrypoint {
  _beforeStart = async () => {
    await notifications(this.ctx).setup({ showInForeground: true });
  };

  _onStart = ({ foreground }: StartEvent) => {
    this.ctx.waitUntil(this.env.DB.prepare("INSERT INTO launches (foreground) VALUES (?)").bind(foreground).run());
  };

  _notifications: NotificationsHandlers = {
    onPush: async (message) => ({ id: message.id, title: "New item", body: await this.env.ITEMS.get(message.id) }),
  };
}
```

A handler receives the event's plain data. `this.env` is the Worker's
environment, typed as `Tokamak.Env`, and `this.ctx` is the invocation's
`TokamakContext`, which [plugins](#calling-plugins) take and whose `waitUntil`
keeps the event running until a promise settles. Type a plugin's property with
the plugin's handlers type, such as `NotificationsHandlers`: its handlers'
parameters then need no types, and TypeScript checks their names and what they
return. A handler is an arrow function, so that `this` is the Worker;
TypeScript rejects a lifecycle handler written as a method.

| Handler | Called | Data |
|---|---|---|
| `_beforeStart` | Once per runtime start, [inside the platform's launch](#_beforestart) | None |
| `_onStart` | Once per runtime start, including when the system starts the app in the background | `{ foreground: boolean }` |
| `_onResume` | Each time the app moves into the foreground, but not when it starts there | None |
| `_onSuspend` | Each time the app moves out of the foreground | None |

| Platform | Resume | Suspend |
|---|---|---|
| iOS | The first scene enters the foreground | The last scene enters the background |
| Android | The first activity starts (`ProcessLifecycleOwner`) | The last activity stops |
| macOS | The app is unhidden, or its window is restored | The app is hidden, or its window is miniaturised |
| Windows | The window is restored | The window is minimised |

Other desktop actions, such as covering the window or switching Spaces, fire
no event.

- **Names:** a member whose name starts with `_` is not an RPC method: pages
  and the app's Worker cannot call it. An event calls one handler: a lifecycle
  event the member it names, and a plugin's event the handler of its name in
  the plugin's property. Plugin ids are unique in an app, so two plugins'
  handlers never share a name. The class can have `_` members of its own.
- **Replies:** an event's reply is what its handler returns. Plugins use it,
  as the notifications plugin shows the notification `onPush` returns.
- **Timing:** every event after `_beforeStart` waits for `_onStart`, and
  `_onResume` and `_onSuspend` run one at a time, in order. An event completes
  when its handler and its `waitUntil` promises settle, or at its deadline: 10
  seconds, 25 seconds for `_onSuspend` on iOS, where the app holds a
  background task while it runs, or 1 second for `_beforeStart`. An event
  whose handler has not returned by the deadline fails.
- **Failures:** a handler that throws is reported with `reportError`. Events
  are not retried.
- **State:** each event runs in a fresh Worker invocation, as each request
  does, so module state does not carry from one event to the next. Keep state
  in a KV, D1 or R2 binding.
- **Cost:** a packaged app runs no Worker for an event whose handler the class
  does not define. The build reads a plugin's handlers from the object its
  property is initialised with.

### `_beforeStart`

`_beforeStart` runs inside the platform's launch, which waits until it returns
or 1 second passes. Use it for what the platform expects before launch
finishes, such as setting up notifications, or starting again the location
services the system relaunched the app for.

| Platform | Launch |
|---|---|
| iOS | `application(_:didFinishLaunchingWithOptions:)` |
| macOS | `applicationDidFinishLaunching(_:)` |
| Android | `Application.onCreate` |
| Windows | Before the window shows |

- The app's stage reads `background` while `_beforeStart` runs. `_onStart`
  reports whether the app started in the foreground.
- The main thread waits for `_beforeStart`, and runs the plugin calls it makes.
  A plugin method that needs the main thread again after it returns does not
  complete until launch has finished: on Apple platforms, an `async` method
  that uses the main actor, such as one that asks for a permission. On
  Windows, `ctx.webview` waits for the window.
- Past the deadline, `_beforeStart` fails as other events do, and launch
  proceeds.
- When the class has no `_beforeStart`, launch does not wait.

Under `tok dev`, events reach the handlers in the development server's
Worker, through Cloudflare's dev registry, and every event is delivered, so
launch always waits for `_beforeStart`: for the whole second while the
development server cannot be reached.
Editing `src/tokamak.ts`, or a module it imports, reloads its handlers. The
dev registry holds one Worker of each name: a second development server of the
same Worker does not receive events, and after a development server is killed,
the next one receives them only once its registration expires, 90 seconds
later.

Builds for Cloudflare and the web include no event code.

## Native plugins

Native capabilities are provided by npm packages: `@tokamakdev/plugin-location`,
`@tokamakdev/plugin-secure-storage`, `@tokamakdev/plugin-local-authentication`,
`@tokamakdev/plugin-notifications` and `@tokamakdev/plugin-files`. Add them to
your project's `dependencies`:

```sh
npm install @tokamakdev/plugin-location
```

`tok build` and `tok dev` include the native code of every plugin listed in
`dependencies`, `devDependencies`, or `peerDependencies`, and of the plugins
those plugins depend on. tokamak finds each package as Node does, in the
nearest `node_modules` of the project or a parent directory, so plugins
installed at a workspace root are included. Each plugin's README describes its
API, and [the plugin guidelines](plugins/GUIDELINES.md) describe writing one.

A plugin with native code also exports each platform family's API, generated
from that code, as `/apple` and `/android`. Tokamak worker code that needs a
platform's own method calls it there, such as `apple(ctx).onVisit()` from
`@tokamakdev/plugin-location/apple`; off the family's platforms its methods
reject with `NotSupportedError`. Each family's module also declares the types
of the plugin's [handlers](#events).

Plugins' native code can depend on Swift packages and Maven artifacts. A build
resolves them, as Swift Package Manager or Gradle resolves any project's
dependencies, and records the versions in `tokamak.lock` in the project, which
you commit. Apple builds use the recorded versions and record any that change,
as Xcode does with `Package.resolved`. Android builds use each recorded
version, or a later one that a dependency requires, as Gradle's lenient
dependency locking does, and record versions when `tokamak.lock` has none for
Android. `tok build <platform> --update-lock` resolves the
platform family's dependencies afresh and records the new versions.

A plugin can also run Worker code through [events](#events), such as
`onPush` of `@tokamakdev/plugin-notifications` for a data-only push
notification, or `onUpdate` and `onRegionTransition` of
`@tokamakdev/plugin-location` for locations that arrive off screen.

`tok build android` produces a release APK, which R8 shrinks by removing
unused code; it keeps every class and member name. The keystore settings sign
the APK; without a keystore, the debug key signs it, so it installs for testing
but cannot be published. Set the passwords through the
`TOKAMAK_ANDROID_KEYSTORE_PASSWORD` and `TOKAMAK_ANDROID_KEY_PASSWORD`
environment variables rather than the configuration. `tok dev` builds debug APKs.

Android builds run lint's `NewApi` check over the shell and plugin sources. A
call to an API newer than the app's minimum SDK fails the build, naming the
file, line and required API level, unless a `Build.VERSION.SDK_INT` check
guards it.

### Calling plugins

Native code runs in the Tokamak worker, `src/tokamak.ts`. A plugin takes the
receiving invocation's `ctx`, which only the Tokamak worker's invocations have:

```ts
// src/tokamak.ts
import { TokamakEntrypoint } from "@tokamakdev/tok";
import { location } from "@tokamakdev/plugin-location";

export default class Native extends TokamakEntrypoint {
  async whereAmI(): Promise<string> {
    const { coords } = await location(this.ctx).getCurrentPosition({ timeout: 10_000 });
    return `${coords.latitude}, ${coords.longitude}`;
  }
}
```

The Tokamak worker's public methods are RPC methods, as a `WorkerEntrypoint`'s
are, apart from those whose names start with `_`. The app's Worker calls them
through `env.TOKAMAK`, and pages through the generated client
`virtual:tokamak/client`:

```ts
// page code
import tokamak from "virtual:tokamak/client";
const here = await tokamak.whereAmI();
```

Each other exported entrypoint class is a service of its own: a class
`DataSync` is `env.TOKAMAK_DATA_SYNC` and
`virtual:tokamak/client/DataSync`. Each plugin's API is one too: pages import
`@tokamakdev/plugin-location/client`, and the app's Worker calls
`env.TOKAMAK_LOCATION`. The Tokamak worker reaches the app's Worker through
`env.MAIN`. Restart `tok dev` after adding, removing or renaming an entrypoint
class or a plugin: the development server sets up the services when it starts.

- **Values:** calls are asynchronous at the caller. Arguments and results are
  structured data; streams are byte `ReadableStream`s, which
  `decodeValues` from `@tokamakdev/plugin/streams` reads as values. Functions
  and class instances do not cross. Failures reject with the plugin's
  `DOMException`.
- **Capabilities:** each client and plugin reports whether each operation is
  implemented where the app runs, such as
  `location.capabilities.getCurrentPosition`, without calling it. It does not
  report permission. `ctx.platform` names the native platform, as does
  `platform` from `@tokamakdev/tok` while modules load. Both are undefined
  without a native host, such as on Cloudflare.
- **The page:** `ctx.webview` reads the page's URL, null without a page,
  navigates the WebView to an app URL, and posts the page a message.
- **`getLifecycleStage(ctx)`**, from `@tokamakdev/tok`, resolves to
  `"foreground"` or `"background"`: the app's stage now. Events report what
  happened, in order, and the stage what is true now, so the two can differ:
  an `_onSuspend` that runs late reads `"foreground"` once the user has
  returned.
- **`NeedsUIError`:** a call that would show UI while the app cannot present it
  rejects at once with a `DOMException` named `NeedsUIError`. iOS and Android
  present UI only in the foreground; a hidden or minimised macOS app still
  shows system prompts. Only a call that would show UI rejects: a permission
  request that would prompt, a biometric prompt, or a secure storage read of a
  value saved with `authentication`. A decided permission answers without UI,
  so `getCurrentPosition()` with permission granted works in the background.
  Unlike `NotAllowedError`, which means the user refused or cancelled, it means
  the app can ask again, for example from `_onResume`. A prompt already on
  screen when the app leaves it stays up.
- **Under `tok dev`,** the development Tokamak worker's calls reach the
  device's plugins through the dev WebSocket. A call waits up to 10 seconds for
  the device to connect, and calls pending when it disconnects reject with
  `NetworkError`.
- **On Cloudflare and the web,** there is no Tokamak worker: `env.TOKAMAK` is
  undefined, and clients run each plugin's browser implementation, which
  rejects with `NotSupportedError` where the web API is missing.
- **On Windows,** which has no native plugins, plugin calls reject with
  `NotSupportedError`.

### Camera and microphone

Pages use `getUserMedia`. The shells grant camera and microphone requests from
the app origin once the app has declared them, and the operating system asks
the user on first use. Other origins keep the WebView's default behavior, and a
refused request rejects with `NotAllowedError`.

| Platform | Declaration |
|---|---|
| iOS | `NSCameraUsageDescription` and `NSMicrophoneUsageDescription` in the `ios.plist` file |
| macOS | The same keys in the `macos.plist` file |
| Android | `android.permission.CAMERA` and `android.permission.RECORD_AUDIO` in the `android.manifest` file |
| Windows | None; the shell asks the user, as it does for location |

### Files on Android

Android's WebView opens no picker or camera for `<input type=file>` and saves no
downloads. On Android, choose files and take photos with
`@tokamakdev/plugin-files`, and open or share a file with its `open`. On iOS and
macOS the WebView's own file input and the Web Share API do these; the plugin's
`capabilities` say which applies.

## Example

[The Astro example](examples/astro) exercises server rendering, static assets,
navigation, WebSockets, lifecycle events recorded in KV, and every first-party
plugin, from the page and from the Tokamak worker's handlers. It installs
`@tokamakdev/tok` from this repository; its README lists the setup.

```sh
tok dev macos --project examples/astro -- pnpm dev
tok build macos --project examples/astro
```

## Contributing

### Requirements

- Rust 1.96 through `rustup`; the repository selects it with
  `rust-toolchain.toml`.
- Node.js 22.18 or newer and pnpm 9.9. Building the runtime crate runs Node to
  strip the types from its TypeScript modules.
- CMake, Clang and libclang, and the native C/C++ toolchain for your host.

Platform-pack work additionally requires:

| Target | Requirements |
| --- | --- |
| Apple | macOS with Xcode |
| Android | Android SDK 36, NDK `29.0.14206865`, Java 17, Gradle, and Bash |
| Windows | 64-bit Windows with Visual Studio 2022 C++ Build Tools and NASM |

Install the JavaScript dependencies once after cloning. The Astro example
installs `@tokamakdev/tok` from `tokamak-cli/npm`, so build that package first:

```sh
npm ci --prefix tokamak-cli/npm
npm run build --prefix tokamak-cli/npm
pnpm --dir tokamak install --frozen-lockfile
pnpm --dir plugins install --frozen-lockfile
pnpm --dir examples/astro install --frozen-lockfile
```

### Build the CLI

```sh
cargo build --release -p tokamak-cli
```

The executable is written to `release/tok` (`tok.exe` on Windows) in Cargo's
target directory, `target/` unless `CARGO_TARGET_DIR` or a Cargo configuration
moves it.

### Build a platform pack

Install the Rust target, then build the runtime and native shell for one target. Apple platform packs also need both macOS host targets because the
pack includes a universal host-side signing tool:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo run -p xtask -- platform-pack --target macos-arm64
```

Platform packs are written to `target/tokamak-platform-packs/<target>`. Run
`cargo run -p tokamak-cli -- targets` to list supported targets.

Each pack declares the settings it accepts in
`platforms/<pack>/build/variables.json`, keyed by platform. A setting has a
`kind` (`string`, or `path` for a path tokamak makes absolute) and a one-line
`description` for `--help`. The build writes the target platform's declarations
into `platform-pack.json`, and `tok` passes each setting to the entrypoint as
`TOKAMAK_<PLATFORM>_<KEY>`, including the app's icon as the absolute path
`TOKAMAK_<PLATFORM>_ICON`, whose format the pack checks. When the app has a
splash screen, `tok` passes all of `TOKAMAK_<PLATFORM>_SPLASH_IMAGE`,
`_IMAGE_DARK`, `_WIDTH`, `_BACKGROUND`, and `_BACKGROUND_DARK` that have a
value, with defaults applied and the images as absolute paths. `tok` runs the
entrypoint from the pack root, where it reads the pack's runtime and shell.

`tok plugin generate` and `tok plugin check` run the entrypoint as
`describe PLUGIN REGISTRATION OUTPUT PLATFORM...`. It compiles the plugin
package at `PLUGIN` for each platform, and writes the methods and events its
registration file `REGISTRATION` lists into `OUTPUT`, as `description.json`
and the native dispatch. It exits with 69 when the host lacks the tools to
compile the plugin.

A build's input holds the lock files of its platform family, from the app's
`tokamak.lock`, in `lock/`. The entrypoint resolves plugins' dependencies as
they pin, and leaves in `lock/` the lock files the build resolved, which `tok`
records in `tokamak.lock`. Without lock files, as after `--update-lock`, it
resolves them afresh.

Each pack declares its minimum OS versions once:
`platforms/apple/build/ios-deployment-target` and `macos-deployment-target`, and
`platforms/android/build/min-sdk`. A pack's tests live with it:
`cargo test -p tokamak-apple-signing` runs the Apple entrypoint on macOS, and
`bash platforms/android/tests/pack.sh` runs the Android entrypoint with fake
Gradle and NDK tools.

### SQLite

The runtime's SQLite is generated into the vendored `libsqlite3-sys` crate with
the version, workerd patches and options that D1 uses.
`libsqlite3-sys/TOKAMAK.md` describes them, and
`cargo run -p xtask -- sqlite` regenerates the source.

### Publish to npm

Merges to `main` publish every npm package with the npm `latest` dist-tag:

- the plugins as `<plugin version>-beta.<run>`;
- `@tokamakdev/tok`, its `@tokamakdev/tok-<host>` binary packages, and the
  `@tokamakdev/platform-<target>` platform packs as
  `<Cargo version>-beta.<run>`. `scripts/package-cli-npm.sh` packages them from
  the release build's CLI and platform-pack archives.

npm Trusted Publishing must be enabled separately for each package for GitHub
user `mantty`, repository `tokamak`, and workflow filename `build.yaml`. A
package must exist before Trusted Publishing can be enabled, so its first
version is published locally.

To package the plugins locally:

```sh
pnpm --dir plugins --filter '@tokamakdev/*' exec pnpm pack --pack-destination "$PWD/artifacts"
```

Packing compiles the JavaScript a package ships into its `dist/`: the build
scripts of the location and notifications plugins, and the
`@tokamakdev/plugin` modules Node loads, `native-protocol` and
`capabilities`. pnpm also replaces `@tokamakdev/plugin`'s `exports` with its
`publishConfig.exports`, which name those compiled modules; npm does not, so
publish the tarballs pnpm packs.

The shared plugin transport package must be published before a plugin that
depends on it. To publish the first plugin packages locally, after packaging
them:

```sh
npm publish ./artifacts/tokamakdev-plugin-<version>.tgz --access public
npm publish ./artifacts/tokamakdev-plugin-location-<version>.tgz --access public
```

A new plugin, CLI or platform-pack package fails to publish from its first
`Build and Pre-Release` run. Publish that run's new packages locally, enable
Trusted Publishing for each, then re-run the failed job. The run's artifacts
are kept for one day. For the platform packs:

```sh
gh run download RUN_ID --repo mantty/tokamak --name tokamak-npm-platform-packs --dir artifacts
for package in ./artifacts/tokamakdev-platform-*.tgz; do
  npm publish "$package" --access public --tag latest
done
gh run rerun RUN_ID --repo mantty/tokamak --failed
```

For a plugin, download the `tokamak-plugins` artifact instead and publish the
new plugin's tarball, for example
`./artifacts/tokamakdev-plugin-notifications-<version>.tgz`.

### Build the example against local sources

tok runs the location and notifications plugins' build scripts from their
`dist/`, which the plugins' build compiles:

```sh
pnpm --dir plugins install --frozen-lockfile
pnpm --dir plugins build
```

After building a platform pack:

```sh
cargo run -p tokamak-cli -- build macos \
  --project examples/astro \
  --platform-pack target/tokamak-platform-packs/macos-arm64
```

Use the local CLI in development mode with:

```sh
cargo run -p tokamak-cli -- dev macos \
  --project examples/astro \
  --platform-pack target/tokamak-platform-packs/macos-arm64 \
  -- pnpm dev
```

### Checks

Runtime contract tests execute the same Worker in packaged QuickJS and pinned
Cloudflare `workerd` with `nodejs_compat` and compatibility date `2026-08-25`.
Node hosts the test runner; it is not
the compatibility reference.

Run the common checks before submitting a change:

```sh
npm ci --prefix tokamak-cli/npm
npm run build --prefix tokamak-cli/npm
npm test --prefix tokamak-cli/npm
pnpm --dir tokamak install --frozen-lockfile
pnpm --dir examples/astro install --frozen-lockfile
pnpm --dir examples/astro run build
cargo fmt --all --check
node scripts/collect-report.mts typecheck
cargo test -p tokamak --features native
node --test tokamak/tests/quickjs_runtime/runtime.test.mts
cargo test -p tokamak-cli --lib --bin tok --test cli --test platform_pack
cargo test -p xtask
bash platforms/android/tests/pack.sh
pnpm --dir plugins lint:ts
pnpm --dir plugins test:ts
```

Platform-specific lint and build-test commands are kept in
[the Checks workflow](.github/workflows/test.yaml).

The `typecheck` report runs `cargo check` and `tsc` for every TypeScript
project. The runtime's builtin modules are TypeScript; the runtime's build
strips their types with Node before compiling them to bytecode.
`tokamak/src/host.generated.d.ts` declares the functions, objects and globals
the Rust code gives them, and is generated from that code. After changing a
host function or a type it passes to JavaScript, regenerate it:

```sh
TOKAMAK_GENERATE=1 cargo test -p tokamak --features native generated_declarations
```

The same test without `TOKAMAK_GENERATE` fails when the committed file is
stale.

The JSON that tok and the runtime exchange with Node has types generated from
their serde types: `tokamak-cli/npm/src/contracts.generated.mts` holds the Vite
plugin's reports, the plugin manifest and the words a plugin id must not start
with, and `plugins/core/src/contracts.generated.ts`, which
`@tokamakdev/plugin/contracts` exports, holds the native message header and a
plugin build script's input.
After changing one of those types, regenerate them:

```sh
TOKAMAK_GENERATE=1 cargo test -p tokamak-cli generated_contracts
```

A first-party plugin's TypeScript API, `src/apple.generated.ts` and
`src/android.generated.ts`, and native dispatch are generated from its native
code. After changing a registered method,
[build the family's platform pack](#build-a-platform-pack) and regenerate them
from the plugin's directory:

```sh
TOKAMAK_PLATFORM_PACK_PATH=$PWD/../../target/tokamak-platform-packs ../../target/debug/tok plugin generate apple
```

`platforms/apple/tests/describe.sh` and `platforms/android/tests/describe.sh`
fail when a committed file differs from what the pack generates.

### Packaged Worker runtime

Each request and event owns a fresh QuickJS runtime, module graph, and temporary filesystem.
Storage bindings share their stores between requests.
The native runtime installs Web globals before evaluating application modules.
Supported builtin imports resolve to runtime-owned modules; they are not bundled
into the application. Builtin JavaScript is precompiled to bytecode when the
runtime is built and embedded in its native library. Application builds use the
prebuilt runtime from the platform pack. Static imports, dynamic imports, and
`process.getBuiltinModule()` share the same implementations within a request.

`cloudflare:workers` exposes `env` and `waitUntil`. Its `waitUntil` uses the same
request task queue as the handler's execution context. Runtime implementation
modules are private. Unsupported builtin imports fail during module loading;
`scheduler.wait()` and `passThroughOnException()` report that they are unsupported.

Text decoding uses WHATWG encoding labels, streaming state, BOM handling, and
fatal/replacement modes. Random bytes come from the operating system.
The contract suite covers these APIs, Base64, binary bodies, and builtin identity;
it is not a claim of complete Workers API coverage. WebAssembly is unsupported.
Tokamak does not emulate historical Cloudflare compatibility-date modes.
