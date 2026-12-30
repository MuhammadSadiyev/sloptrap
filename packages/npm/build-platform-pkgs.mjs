#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";

const [version, artifactsDir] = process.argv.slice(2);
if (!version || !artifactsDir) {
  console.error("usage: build-platform-pkgs.mjs <version> <artifacts-dir>");
  process.exit(1);
}

const TARGETS = [
  { pkg: "linux-x64", npmName: "sloptrap-linux-x64", os: "linux", cpu: "x64", ext: "" },
  { pkg: "linux-arm64", npmName: "sloptrap-linux-arm64", os: "linux", cpu: "arm64", ext: "" },
  { pkg: "darwin-arm64", npmName: "sloptrap-darwin-arm64", os: "darwin", cpu: "arm64", ext: "" },
  { pkg: "darwin-x64", npmName: "sloptrap-darwin-x64", os: "darwin", cpu: "x64", ext: "" },
  { pkg: "win32-x64", npmName: "@sloptrap/win32-x64", os: "win32", cpu: "x64", ext: ".exe" },
];

const distRoot = path.resolve("packages/npm/dist");
const repoLicense = path.resolve("LICENSE");
const repoReadme = path.resolve("README.md");
fs.rmSync(distRoot, { recursive: true, force: true });

for (const t of TARGETS) {
  const pkgName = `sloptrap-${t.pkg}`;
  const pkgDir = path.join(distRoot, pkgName);
  const binDir = path.join(pkgDir, "bin");
  fs.mkdirSync(binDir, { recursive: true });

  const srcBin = path.join(artifactsDir, `${pkgName}${t.ext}`);
  const dstBin = path.join(binDir, `sloptrap${t.ext}`);
  fs.copyFileSync(srcBin, dstBin);
  if (!t.ext) fs.chmodSync(dstBin, 0o755);
  fs.copyFileSync(repoLicense, path.join(pkgDir, "LICENSE"));

  const manifest = {
    name: t.npmName,
    version,
    description: `Prebuilt sloptrap binary for ${t.os} (${t.cpu})`,
    license: "MIT",
    repository: {
      type: "git",
      url: "git+https://github.com/MuhammadSadiyev/sloptrap.git",
    },
    os: [t.os],
    cpu: [t.cpu],
    files: [`bin/sloptrap${t.ext}`, "LICENSE"],
  };
  fs.writeFileSync(
    path.join(pkgDir, "package.json"),
    JSON.stringify(manifest, null, 2) + "\n"
  );
}

// Stage the publishable root package under dist/root without mutating tracked files.
const rootStageDir = path.join(distRoot, "root");
const rootBinDir = path.join(rootStageDir, "bin");
fs.mkdirSync(rootBinDir, { recursive: true });

const rootBinSrc = path.resolve("packages/npm/sloptrap/bin/sloptrap.js");
const rootBinDst = path.join(rootBinDir, "sloptrap.js");
fs.copyFileSync(rootBinSrc, rootBinDst);
if (process.platform !== "win32") fs.chmodSync(rootBinDst, 0o755);

fs.copyFileSync(repoLicense, path.join(rootStageDir, "LICENSE"));

const readmeContent = fs
  .readFileSync(repoReadme, "utf8")
  .replaceAll(
    "(assets/demo.gif)",
    "(https://raw.githubusercontent.com/MuhammadSadiyev/sloptrap/main/assets/demo.gif)"
  )
  .replaceAll(
    "(README.md)",
    "(https://github.com/MuhammadSadiyev/sloptrap/blob/main/README.md)"
  )
  .replaceAll(
    "(README_ZH.md)",
    "(https://github.com/MuhammadSadiyev/sloptrap/blob/main/README_ZH.md)"
  );
fs.writeFileSync(path.join(rootStageDir, "README.md"), readmeContent);

const rootPkgPath = path.resolve("packages/npm/sloptrap/package.json");
const rootPkg = JSON.parse(fs.readFileSync(rootPkgPath, "utf8"));
rootPkg.version = version;
for (const dep of Object.keys(rootPkg.optionalDependencies)) {
  rootPkg.optionalDependencies[dep] = version;
}
fs.writeFileSync(
  path.join(rootStageDir, "package.json"),
  JSON.stringify(rootPkg, null, 2) + "\n"
);
console.log(
  `Prepared 5 sloptrap-* platform packages + root sloptrap package for v${version}`
);
