import { execFile } from "node:child_process";
import { cp, mkdir, readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { promisify } from "node:util";
import sharp from "sharp";

const run = promisify(execFile);
const root = resolve(dirname(new URL(import.meta.url).pathname), "..");
const svg = await readFile(resolve(root, "public/icon.svg"));
await mkdir(resolve(root, "public"), { recursive: true });
for (const size of [192, 512]) {
  await sharp(svg, { density: 384 })
    .resize(size, size)
    .png({ compressionLevel: 9 })
    .toFile(resolve(root, `public/icon-${size}.png`));
  console.log(`wrote public/icon-${size}.png`);
}

// The desktop and Android icon sets come from the same monogram.
await run(resolve(root, "node_modules/.bin/tauri"), ["icon", "public/icon.svg"], {
  cwd: root,
});
console.log("wrote src-tauri/icons/**");

// `tauri icon` refreshes src-tauri/icons/android, but Gradle reads the generated
// project's own res/ tree, so the launcher art has to be copied across too.
const androidRes = resolve(root, "src-tauri/gen/android/app/src/main/res");
if (existsSync(androidRes)) {
  for (const density of ["mdpi", "hdpi", "xhdpi", "xxhdpi", "xxxhdpi"]) {
    await mkdir(resolve(androidRes, `mipmap-${density}`), { recursive: true });
    await cp(
      resolve(root, `src-tauri/icons/android/mipmap-${density}`),
      resolve(androidRes, `mipmap-${density}`),
      { recursive: true },
    );
  }
  console.log("synced src-tauri/gen/android/app/src/main/res/mipmap-*");
}
