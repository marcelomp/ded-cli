# Regenerating the README renders

The README's demo GIF (`docs/img/ded-demo.gif`) and the kill-confirmation
still (`docs/img/ded-confirm.svg`) are generated from the real UI code by
two ignored tests in `src/ui.rs` — `render_gif_frames` and
`render_readme_frames`. The SVG stills are committed as-is; the GIF is
assembled from rasterized frames. To regenerate after a UI change:

```sh
export PATH="$HOME/.cargo/bin:$PATH"

# 1. Emit the frames (SVG per keystroke, and the stills).
GIF_FRAMES_DIR=/tmp/gif cargo test render_gif_frames -- --ignored --nocapture
FRAMES_DIR=/tmp/stills cargo test render_readme_frames -- --ignored --nocapture

# 2. Install the rasterizer's dependency (once) and rasterize.
(cd dev/render && npm install)
(cd /tmp/gif && node "$OLDPWD/dev/render/rasterize.js" . /tmp/gif-png frame-*.svg)

# 3. Hold the last frame so the loop rests on the prompt, then assemble.
for n in 13 14 15; do cp /tmp/gif-png/frame-12.png /tmp/gif-png/frame-$n.png; done
ffmpeg -framerate 7 -i /tmp/gif-png/frame-%02d.png -filter_complex \
  "[0:v]split[a][b];[a]palettegen[p];[b][p]paletteuse" docs/img/ded-demo.gif

# 4. Refresh the still the README embeds.
cp /tmp/stills/ded-confirm.svg docs/img/ded-confirm.svg
```

`ffmpeg` and a recent Node are the only external tools; `sharp` comes from
npm. The frames are 100×24 cells at 12×24 px, so the assets land at
2400×1152.
