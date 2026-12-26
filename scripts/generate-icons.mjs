import { mkdir, readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import sharp from "sharp";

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
