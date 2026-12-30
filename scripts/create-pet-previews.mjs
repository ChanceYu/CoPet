// Generate single-frame `preview.webp` thumbnails for built-in pets (`pnpm pets:previews`).
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const petsDir = join(root, "src-tauri/assets/pets");

const petIds = readdirSync(petsDir, { withFileTypes: true })
  .filter(
    (entry) =>
      entry.isDirectory() && existsSync(join(petsDir, entry.name, "pet.json")),
  )
  .map((entry) => entry.name)
  .sort((a, b) => a.localeCompare(b, "en"));

if (petIds.length === 0) {
  throw new Error(`No pet packages found in ${petsDir}`);
}

let totalPreviewBytes = 0;

for (const id of petIds) {
  const dir = join(petsDir, id);
  const manifest = JSON.parse(readFileSync(join(dir, "pet.json"), "utf8"));
  const frameWidth = manifest.frameWidth ?? 192;
  const frameHeight = manifest.frameHeight ?? 208;
  const rawRatio = manifest.copet?.spritePixelRatio;
  const ratio =
    typeof rawRatio === "number" &&
    rawRatio > 1 &&
    frameWidth % rawRatio === 0 &&
    frameHeight % rawRatio === 0
      ? rawRatio
      : 1;
  const targetWidth = Math.max(1, Math.floor(frameWidth / ratio));
  const targetHeight = Math.max(1, Math.floor(frameHeight / ratio));

  const sheet = ["spritesheet.webp", "spritesheet.png"]
    .map((file) => join(dir, file))
    .find((candidate) => existsSync(candidate));
  if (!sheet) {
    throw new Error(`Missing spritesheet in ${dir}`);
  }

  const output = join(dir, "preview.webp");
  const args = [
    sheet,
    "-crop",
    `${frameWidth}x${frameHeight}+0+0`,
    "+repage",
  ];
  if (targetWidth !== frameWidth || targetHeight !== frameHeight) {
    args.push("-filter", "Lanczos", "-resize", `${targetWidth}x${targetHeight}!`);
  }
  args.push("-strip", "-quality", "86", output);
  execFileSync("magick", args, { stdio: "inherit" });
  totalPreviewBytes += statSync(output).size;
}

console.log(
  `Generated ${petIds.length} pet previews (${(totalPreviewBytes / 1024).toFixed(1)} KB total)`,
);
