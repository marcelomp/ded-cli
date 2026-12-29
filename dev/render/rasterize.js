// Rasterize the ded SVG frames to PNG with sharp (libvips + librsvg).
// Usage: node rasterize.js <in-dir> <out-dir> <files...>
const sharp = require('sharp');
const path = require('path');
const fs = require('fs');

const [inDir, outDir] = process.argv.slice(2);
const files = process.argv.slice(4);
fs.mkdirSync(outDir, { recursive: true });

(async () => {
  for (const f of files) {
    const out = path.join(outDir, f.replace(/\.svg$/, '.png'));
    await sharp(path.join(inDir, f), { density: 144 })
      .png()
      .toFile(out);
    console.log('wrote', out);
  }
})();
