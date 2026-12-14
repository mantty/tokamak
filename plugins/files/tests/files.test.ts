import assert from "node:assert/strict";
import { test } from "node:test";

import { connectNative } from "@tokamakdev/plugin/testing";

import { files as createApi } from "../src/index.js";

const turn = () => new Promise((resolve) => setImmediate(resolve));

void test("requires a Tokamak invocation context", () => {
  // @ts-expect-error -- native APIs require a receiving invocation.
  assert.throws(() => createApi(), TypeError);
});

void test("picks a file and returns its contents", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const picked = files.pick({ accept: ["application/pdf", ".png"], multiple: true });
  assert.deepEqual(native.lastRequest(), {
    type: "call",
    plugin: "files",
    method: "pick",
    arguments: { accept: ["application/pdf", ".png"], multiple: true },
  });
  native.respond({ value: [{ id: "a", name: "scan.pdf", type: "application/pdf", size: 3 }] });
  await turn();

  assert.deepEqual(native.lastRequest(), {
    type: "call",
    plugin: "files",
    method: "read",
    arguments: { id: "a" },
  });
  native.respondBytes(new Uint8Array([1, 2, 3]));

  assert.deepEqual(await picked, [
    { name: "scan.pdf", type: "application/pdf", bytes: new Uint8Array([1, 2, 3]) },
  ]);
});

void test("picks any single file by default", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const picked = files.pick();
  assert.deepEqual(native.lastRequest().arguments, { accept: [], multiple: false });
  native.respond({ value: [] });

  assert.deepEqual(await picked, []);
});

void test("takes a photo", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const photo = files.takePhoto();
  assert.equal(native.lastRequest().method, "takePhoto");
  native.respond({ value: { id: "b", name: "photo-1.jpg", type: "image/jpeg", size: 1 } });
  await turn();
  assert.deepEqual(native.lastRequest().arguments, { id: "b" });
  native.respondBytes(new Uint8Array([9]));

  assert.deepEqual(await photo, { name: "photo-1.jpg", type: "image/jpeg", bytes: new Uint8Array([9]) });
});

void test("resolves to null when the photo is cancelled", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const photo = files.takePhoto();
  native.respond({ value: null });

  assert.equal(await photo, null);
});

void test("rejects a refused camera permission", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const photo = files.takePhoto();
  native.respond({ error: { name: "NotAllowedError", message: "Camera permission was refused" } });

  await assert.rejects(photo, (error: unknown) => error instanceof DOMException && error.name === "NotAllowedError");
});

void test("opens a file from a byte stream", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const body = new Blob(["BEGIN:VCALENDAR"], { type: "text/calendar" }).stream();
  const opened = files.open({ name: "appointment.ics", type: "text/calendar" }, body);
  assert.deepEqual(native.lastRequest(), {
    type: "call",
    plugin: "files",
    method: "open",
    arguments: { name: "appointment.ics", type: "text/calendar" },
  });
  native.respond({ value: null });

  await opened;
});

void test("leaves the type to the name's extension when absent", async () => {
  const native = connectNative("android");
  const files = createApi(native.ctx);

  const opened = files.open({ name: "notes.pdf" }, new Blob([]).stream());
  assert.deepEqual(native.lastRequest().arguments, { name: "notes.pdf", type: "" });
  native.respond({ value: null });

  await opened;
});

void test("is not supported off Android", async () => {
  const native = connectNative("ios");
  const files = createApi(native.ctx);

  await assert.rejects(files.pick(), (error: unknown) => error instanceof DOMException && error.name === "NotSupportedError");
});
