#!/usr/bin/env node
"use strict";

const { spawnSync } = require("node:child_process");

const PLATFORMS = {
  "linux-x64": { pkg: "@sloptrap/linux-x64", bin: "sloptrap" },
  "linux-arm64": { pkg: "@sloptrap/linux-arm64", bin: "sloptrap" },
  "darwin-arm64": { pkg: "@sloptrap/darwin-arm64", bin: "sloptrap" },
  "darwin-x64": { pkg: "@sloptrap/darwin-x64", bin: "sloptrap" },
  "win32-x64": { pkg: "@sloptrap/win32-x64", bin: "sloptrap.exe" },
};

const key = `${process.platform}-${process.arch}`;
const target = PLATFORMS[key];

if (!target) {
  console.error(
    `sloptrap: unsupported platform '${key}'. Install from source with: cargo install sloptrap`
  );
  process.exit(1);
}

let binPath;
try {
  binPath = require.resolve(`${target.pkg}/bin/${target.bin}`);
} catch {
  console.error(
    `sloptrap: missing optional binary package '${target.pkg}'. Try reinstalling without --omit=optional or install via: cargo install sloptrap`
  );
  process.exit(1);
}

const result = spawnSync(binPath, process.argv.slice(2), { stdio: "inherit" });
if (result.error) {
  console.error(`sloptrap: failed to launch binary: ${result.error.message}`);
  process.exit(1);
}
process.exit(typeof result.status === "number" ? result.status : 1);
