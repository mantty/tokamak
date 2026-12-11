import { capabilitiesOf, platformApi, type TokamakContext } from "@tokamakdev/plugin";

import { android, type ChosenFile } from "./android.generated.js";

export interface PickOptions {
  /** MIME types such as `image/*`, or extensions such as `.pdf`, as `<input accept>` takes them. Any file when empty. */
  readonly accept?: readonly string[];
  /** Whether the user may choose several files. */
  readonly multiple?: boolean;
}

/** A file the user chose or took. */
export interface PickedFile {
  readonly name: string;
  /** The file's MIME type, or `application/octet-stream` when unknown. */
  readonly type: string;
  readonly bytes: Uint8Array;
}

/** A file to open. */
export interface FileDetails {
  readonly name: string;
  /** The file's MIME type; the name's extension decides when absent. */
  readonly type?: string;
}

export function files(ctx: TokamakContext) {
  const native = platformApi(ctx, { android });
  const read = (file: ChosenFile): Promise<PickedFile> =>
    native.read(file.id).then((bytes) => ({ name: file.name, type: file.type, bytes }));
  return {
    /** Whether each operation is implemented where the app runs, without calling it. Permission is not reported. */
    get capabilities(): Readonly<Record<string, boolean>> {
      return capabilitiesOf(ctx, "files");
    },

    /**
     * Opens the system picker. Resolves to the files the user chose, none when they cancel.
     * Rejects with `NeedsUIError` while the app is off screen.
     */
    pick: async (options: PickOptions = {}): Promise<PickedFile[]> => {
      const chosen = await native.pick([...(options.accept ?? [])], options.multiple ?? false);
      return Promise.all(chosen.map(read));
    },

    /**
     * Opens the camera app to take one photo. Resolves to it, or null when the user cancels.
     * Rejects with `NotAllowedError` when the app declares the camera permission and the user
     * refuses it, and with `NeedsUIError` while the app is off screen.
     */
    takePhoto: async (): Promise<PickedFile | null> => {
      const photo = await native.takePhoto();
      return photo ? read(photo) : null;
    },

    /**
     * Opens `body` in an app that handles its type, such as a calendar for an `.ics` file, or
     * offers it to share when none does. Rejects with `NeedsUIError` while the app is off screen.
     */
    open: (file: FileDetails, body: ReadableStream<Uint8Array>): Promise<void> =>
      native.open(file.name, file.type ?? "", body),
  };
}
