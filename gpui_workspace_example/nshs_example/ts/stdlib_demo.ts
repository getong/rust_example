// Standard library modules: Node.js-style names provided by nshs.
// `host::registry::register_std` enables these extensions on the VM.

import path, { posix } from "path";
import os from "os";
import * as fsp from "fs/promises";
import crypto from "crypto";
import zlib from "zlib";
import { Buffer } from "buffer";
import { URL } from "url";
import { EventEmitter } from "events";
import process from "process";

export function pathsAndOs(): string {
  const p = posix.join("/srv", "app", "logs", "..", "out.txt");
  const parsed = posix.parse(p);
  return [
    `join=${p}`,
    `ext=${parsed.ext}`,
    `name=${parsed.name}`,
    `platform=${os.platform()}`,
    `arch=${os.arch()}`,
  ].join(" | ");
}

export function cryptoAndZlib(): string {
  const digest = crypto.createHash("sha256").update("hello world").digest("hex");
  const hmac = crypto.createHmac("sha1", "key").update("data").digest("hex").slice(0, 12);
  const source = "nshs typescript runtime ".repeat(8);
  const zipped = zlib.gzipSync(source);
  const restored = zlib.gunzipSync(zipped).toString("utf8");
  const crc = zlib.crc32("hello world");
  return [
    `sha256=${digest.slice(0, 16)}`,
    `hmac=${hmac}`,
    `gzip=${zipped.length}B`,
    `roundtrip=${restored === source}`,
    `crc32=${crc}`,
  ].join(" | ");
}

export async function filesAndUrl(dir: string): Promise<string> {
  const file = path.join(dir, "nshs-demo.txt");
  await fsp.writeFile(file, "written by nshs", "utf8");
  const text = await fsp.readFile(file, "utf8");
  await fsp.unlink(file);
  const u = new URL("https://nsh.dev/docs/intro?lang=ts");
  return [
    `file=${text}`,
    `url=${u.hostname}${u.pathname}?${u.searchParams.get("lang")}`,
    `buf=${Buffer.from("hi", "utf8").toString("hex")}`,
  ].join(" | ");
}

export let filesResult = "";
export function startFilesAndUrl(dir: string): void {
  void filesAndUrl(dir).then((s: string): void => {
    filesResult = s;
  });
}
export function getFilesResult(): string {
  return filesResult;
}

export function eventsAndArgs(): string {
  const bus = new EventEmitter();
  const received: string[] = [];
  bus.on("tick", (n: number): void => {
    received.push("t" + n);
  });
  bus.emit("tick", 1);
  bus.emit("tick", 2);
  return `events=${received.join(",")} | argv=${process.argv.slice(1).join("/")}`;
}
