# @tokamakdev/plugin-files

Choosing files, taking photos and opening files on Android, where the WebView
does none of these by itself.

Add it to your project's dependencies:

```sh
npm install @tokamakdev/plugin-files
```

Pages import the generated `/client` SDK. In `src/tokamak.ts`, import the
package root and call its factory with the handler's `ctx`. The main worker
uses its generated `env.TOKAMAK_FILES` service binding when present.

```ts
import files from "@tokamakdev/plugin-files/client";

if (files.capabilities.pick) {
  const [chosen] = await files.pick({ accept: ["application/pdf", "image/*"] });
  if (chosen) upload(new File([chosen.bytes], chosen.name, { type: chosen.type }));
}

const photo = await files.takePhoto(); // null when cancelled

const invite = new Blob([ics], { type: "text/calendar" });
await files.open({ name: "appointment.ics", type: invite.type }, invite.stream());
```

`pick` opens the system picker. `accept` takes what `<input accept>` takes:
MIME types such as `image/*`, or extensions such as `.pdf`; any file when
empty. With `multiple`, the user may choose several. It resolves to the files
chosen, each `{ name, type, bytes }`, and to none when the user cancels.

`takePhoto` opens the camera app to take one photo, and resolves to it, or to
null when the user cancels. An app that declares the `CAMERA` permission, for
example for `getUserMedia`, must hold it to use the camera app, so the user is
asked for it first, and a refusal rejects with `NotAllowedError`. An app that
doesn't declare it needs no permission.

`open` saves the file and opens it in an app that handles its type, such as a
calendar for an `.ics` file or a viewer for a PDF, or offers it to share when no
app does. The body is a byte stream, so a large file isn't held in memory.

All three reject with `NeedsUIError` while the app is off screen, and `pick` and
`takePhoto` with `NotSupportedError` when no app can choose files or take
photos.

The plugin keeps chosen files and photos in the app's cache until it returns
them, and clears what an earlier run left there when it starts. Opened files
stay in the cache, where Android removes them when it needs the space.

## Platforms

- **Android:** the system picker (`ACTION_GET_CONTENT`, which Android 13 and
  later show as the photo picker for images), the camera app
  (`ACTION_IMAGE_CAPTURE`), and the app for a file's type (`ACTION_VIEW`), else
  the share sheet. The plugin opens them from an activity of its own and shares
  files with them through a `FileProvider` at `<applicationId>.tokamak.files`.
- **iOS, macOS, web and Windows:** no implementation; calls reject with
  `NotSupportedError`. On iOS and macOS, `<input type=file>` already offers
  files, photos and the camera, and the Web Share API saves and shares files.
  Check `files.capabilities` to choose.
