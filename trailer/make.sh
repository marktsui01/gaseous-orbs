#!/usr/bin/env bash
# Builds the trailer from the game itself: make.sh for the wide version, TALL=1 make.sh for portrait.
# Needs ffmpeg, node with Playwright, npm, and python3 with numpy, Pillow, fonttools and brotli. Takes 15-20
# minutes on 4 cores without a GPU. Everything is written to trailer/work (or work-tall). Finished clips are
# kept, so delete fr/<clip> in there to film that clip again.
set -euo pipefail
cd "$(dirname "$0")"; D=$PWD
# Runs jobs side by side and stops if any of them fails.
together() { local pids=() p; for j in "$@"; do bash -c "$j" & pids+=($!); done; for p in "${pids[@]}"; do wait "$p"; done; }
export D; W=work${TALL:+-tall}
cargo build --release --bin server
mkdir -p "$W"/{db,fr,ui,ti,font} && cd "$W"
if [ ! -f font/s5.woff2 ]; then
  (cd font && npm pack -s @fontsource/michroma@6.0.2 @fontsource/saira@6.0.2 >/dev/null
   for f in *.tgz; do mkdir -p "x_$f" && tar xzf "$f" -C "x_$f"; done
   cp x_*michroma*/package/files/michroma-latin-400-normal.woff2 m.woff2
   cp x_*saira*/package/files/saira-latin-300-normal.woff2 s3.woff2
   python3 -c "from fontTools.ttLib import TTFont; f=TTFont('m.woff2'); f.flavor=None; f.save('m.ttf')"
   cp x_*saira*/package/files/saira-latin-500-normal.woff2 s5.woff2)
fi
[ -f years/42/110.json ] || node "$D/play.mjs" 3301 42 110            # the AI war on the map
together 'node "$D/ui.cjs" design 3311' 'node "$D/ui.cjs" race 3312' 'node "$D/ui.cjs" planet 3313'
LAST=phone; [ -z "${TALL:-}" ] || LAST=       # the portrait cut has no phone shot
together 'node "$D/ui.cjs" phone 3314' 'node "$D/ui.cjs" lobby 3315' 'node "$D/titles.cjs"' 'node "$D/neb.cjs"'
together 'node "$D/mapfilm.cjs" 0 315' 'node "$D/sfx.cjs"' 'python3 "$D/music.py"'
together 'node "$D/clip.cjs" full open b01 b04 b07 b10 b13' 'node "$D/clip.cjs" full reveal b02 b05 b08 b11 tac' "node \"\$D/clip.cjs\" full $LAST b03 b06 b09 end"
python3 "$D/mix.py"
together 'python3 "$D/edit.py" seg 0 600' 'python3 "$D/edit.py" seg 600 1200' 'python3 "$D/edit.py" seg 1200 1800'
printf "file 'seg_%s.mkv'\n" 0000 0600 1200 > list.txt
ffmpeg -v error -y -f concat -safe 0 -i list.txt -i final.wav -c:v libx264 -preset medium -crf 18 -maxrate 20M -bufsize 30M \
  -pix_fmt yuv420p -color_primaries bt709 -color_trc bt709 -colorspace bt709 -vf scale=out_color_matrix=bt709:out_range=tv \
  -c:a aac -b:a 256k -movflags +faststart -shortest "gaseous-orbs-trailer${TALL:+-tall}.mp4"
echo "Done: $PWD/gaseous-orbs-trailer${TALL:+-tall}.mp4"
