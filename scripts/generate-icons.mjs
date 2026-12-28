import { execFile } from "node:child_process";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { rm } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { promisify } from "node:util";
import sharp from "sharp";

const run = promisify(execFile);
const root = resolve(dirname(new URL(import.meta.url).pathname), "..");
const svg = await readFile(resolve(root, "public/icon.svg"));
const mark = await readFile(resolve(root, "public/icon-mark.svg"));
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

const androidRes = resolve(root, "src-tauri/gen/android/app/src/main/res");
const densities = { mdpi: 1, hdpi: 1.5, xhdpi: 2, xxhdpi: 3, xxxhdpi: 4 };

if (existsSync(androidRes)) {
  // Gradle reads the generated project's own res/ tree, so the launcher art has
  // to be copied across too.
  for (const density of Object.keys(densities)) {
    await mkdir(resolve(androidRes, `mipmap-${density}`), { recursive: true });
    await cp(
      resolve(root, `src-tauri/icons/android/mipmap-${density}`),
      resolve(androidRes, `mipmap-${density}`),
      { recursive: true },
    );
  }

  // `tauri icon` builds the adaptive foreground from the full plate, so the
  // launcher crops a rounded square inside its own mask and the mark ends up
  // small on a black blob. The foreground is rebuilt from the mark alone.
  for (const [density, factor] of Object.entries(densities)) {
    const px = Math.round(108 * factor);
    await sharp(mark, { density: 384 })
      .resize(px, px, { fit: "contain", background: { r: 0, g: 0, b: 0, alpha: 0 } })
      .png({ compressionLevel: 9 })
      .toFile(resolve(androidRes, `mipmap-${density}`, "ic_launcher_foreground.png"));
  }

  // Android 8+ renders the adaptive icon, and the anydpi directory was never
  // copied from src-tauri/icons/android, so the launcher fell back to the flat
  // PNG plate.
  await mkdir(resolve(androidRes, "mipmap-anydpi-v26"), { recursive: true });
  const adaptive = `<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
  <background android:drawable="@drawable/ic_launcher_background" />
  <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
`;
  for (const name of ["ic_launcher.xml", "ic_launcher_round.xml"]) {
    await writeFile(resolve(androidRes, "mipmap-anydpi-v26", name), adaptive);
  }

  // `tauri icon` also drops a white color under values/ that nothing reads now
  // that the adaptive background is the gradient drawable.
  await rm(resolve(androidRes, "values/ic_launcher_background.xml"), { force: true });

  await writeFile(
    resolve(androidRes, "drawable/ic_launcher_background.xml"),
    `<?xml version="1.0" encoding="utf-8"?>
<shape xmlns:android="http://schemas.android.com/apk/res/android"
    android:shape="rectangle">
  <gradient
      android:angle="315"
      android:startColor="#1C1C21"
      android:endColor="#09090B"
      android:type="linear" />
</shape>
`,
  );

  // Splash art: the mark on the window background, plus a larger copy for the
  // Android 12 system splash.
  await mkdir(resolve(androidRes, "drawable-nodpi"), { recursive: true });
  await sharp(mark, { density: 384 })
    .resize(360, 360, { fit: "contain", background: { r: 0, g: 0, b: 0, alpha: 0 } })
    .png({ compressionLevel: 9 })
    .toFile(resolve(androidRes, "drawable-nodpi/axo_splash_mark.png"));

  await writeFile(
    resolve(androidRes, "drawable/axo_splash.xml"),
    `<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
  <item>
    <shape android:shape="rectangle">
      <gradient
          android:angle="270"
          android:startColor="#0E1620"
          android:centerColor="#09090B"
          android:endColor="#050506"
          android:type="linear" />
    </shape>
  </item>
  <item
      android:width="132dp"
      android:height="132dp"
      android:gravity="center"
      android:drawable="@drawable/axo_splash_mark" />
</layer-list>
`,
  );

  console.log("wrote launcher + splash art into src-tauri/gen/android/app/src/main/res");
}
