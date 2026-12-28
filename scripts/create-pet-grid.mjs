// Regenerate the shared README image with `pnpm pets:grid` (ImageMagick 7).
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const petsDir = join(root, "src-tauri/assets/pets");
const output = join(root, "public/built-in-pets.png");
const columns = 5;
const cellWidth = 246;
const cellHeight = 294;
const line = 2;

// Keep the three brand pets first, then the README's original directory order.
const featured = ["copet-neo", "copet-nia", "copet-mecha"];
const rank = (id) => (featured.includes(id) ? featured.indexOf(id) : featured.length);
const pets = readdirSync(petsDir, { withFileTypes: true })
  .filter((entry) => entry.isDirectory() && existsSync(join(petsDir, entry.name, "pet.json")))
  .map((entry) => entry.name)
  .sort((a, b) => rank(a) - rank(b) || a.localeCompare(b, "en"));
if (!pets.length) throw new Error(`No pet packages in ${petsDir}`);

const rows = Math.ceil(pets.length / columns);
const fonts = execFileSync("magick", ["-list", "font"], { encoding: "utf8" });
const font = ["Arial", "Liberation-Sans", "DejaVu-Sans"].find((name) =>
  new RegExp(`Font: ${name}$`, "m").test(fonts),
);
const gridSize = `${columns * cellWidth + line}x${rows * cellHeight + line}`;
const cellSize = `${cellWidth - line}x${cellHeight - line}`;
const args = ["-size", gridSize, "xc:#d1d9e0"];
if (font) args.push("-font", font);

for (let i = 0; i < rows * columns; i++) {
  const row = Math.floor(i / columns);
  const col = i % columns;
  args.push("(", "-size", cellSize, row % 2 ? "xc:#f6f8fa" : "xc:white");

  if (i < pets.length) {
    const dir = join(petsDir, pets[i]);
    const { displayName, frameWidth = 192, frameHeight = 208 } = JSON.parse(
      readFileSync(join(dir, "pet.json"), "utf8"),
    );
    const sheet = ["spritesheet.webp", "spritesheet.png"]
      .map((file) => join(dir, file))
      .find((path) => existsSync(path));
    if (!sheet || !displayName) throw new Error(`Missing sprite or displayName in ${dir}`);

    // The first idle frame is the static pose. Crop in source pixels before scaling.
    args.push(
      "(", sheet, "-crop", `${frameWidth}x${frameHeight}+0+0`, "+repage", "-resize", "192x208", ")",
      "-gravity", "North", "-geometry", "+0+14", "-composite",
      "-gravity", "South", "-fill", "#1f2328",
      "-pointsize", "24", "-annotate", "+0+12", displayName,
    );
  }

  const offset = `+${col * cellWidth + line}+${row * cellHeight + line}`;
  args.push(")", "-gravity", "NorthWest", "-geometry", offset, "-composite");
}

execFileSync("magick", [...args, "-strip", `PNG24:${output}`], { stdio: "inherit" });
console.log(`Generated public/built-in-pets.png (${columns} × ${rows}, ${pets.length} pets)`);
