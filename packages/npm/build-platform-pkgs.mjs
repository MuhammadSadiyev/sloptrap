#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";

const [version, artifactsDir] = process.argv.slice(2);
if (!version || !artifactsDir) {
  console.error("usage: build-platform-pkgs.mjs <version> <artifacts-dir>");
  process.exit(1);
}

const TARGETS = [
  { pkg: "linux-x64", os: "linux", cpu: "x64", ext: "" },
  { pkg: "linux-arm64", os: "linux", cpu: "arm64", ext: "" },
  { pkg: "darwin-arm64", os: "darwin", cpu: "arm64", ext: "" },
  { pkg: "darwin-x64", os: "darwin", cpu: "x64", ext: "" },
  { pkg: "win32-x64", os: "win32", cpu: "x64", ext: ".exe" },
];

const distRoot = path.resolve("packages/npm/dist");
fs.rmSync(distRoot, { recursive: true, force: true });

for (const t of TARGETS) {
  const pkgDir = path.join(distRoot, t.pkg);
  const binDir = path.join(pkgDir, "bin");
  fs.mkdirSync(binDir, { recursive: true });

  const srcBin = path.join(artifactsDir, `sloptrap-${t.pkg}${t.ext}`);
  const dstBin = path.join(binDir, `sloptrap${t.ext}`);
  fs.copyFileSync(srcBin, dstBin);
  if (!t.ext) fs.chmodSync(dstBin, 0o755);

  const manifest = {
    name: `@sloptrap/${t.pkg}`,
    version,
    description: `Prebuilt sloptrap binary for ${t.os} (${t.cpu})`,
    license: "MIT",
    repository: {
      type: "git",
      url: "https://github.com/MuhammadSadiyev/sloptrap.git",
    },
    os: [t.os],
    cpu: [t.cpu],
    files: [`bin/sloptrap${t.ext}`],
  };
  fs.writeFileSync(
    path.join(pkgDir, "package.json"),
    JSON.stringify(manifest, null, 2) + "\n"
  );
}

// Keep root package.json versions aligned with the release tag.
const rootPkgPath = path.resolve("packages/npm/sloptrap/package.json");
const rootPkg = JSON.parse(fs.readFileSync(rootPkgPath, "utf8"));
rootPkg.version = version;
for (const dep of Object.keys(rootPkg.optionalDependencies)) {
  rootPkg.optionalDependencies[dep] = version;
}
fs.writeFileSync(rootPkgPath, JSON.stringify(rootPkg, null, 2) + "\n");
console.log(`Prepared 5 @sloptrap/* platform packages for v${version}`);
