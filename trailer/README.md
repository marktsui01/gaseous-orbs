# Trailer

Scripts that film the 60-second trailer from the game itself. This is a side project: nothing in the game uses it.

    trailer/make.sh           # wide, 1920x1080: trailer/work/gaseous-orbs-trailer.mp4
    TALL=1 trailer/make.sh    # portrait, 1080x1920: trailer/work-tall/gaseous-orbs-trailer-tall.mp4

The portrait version is filmed again rather than cropped, shows fewer screens for longer, and leaves out the phones.

| To change | Edit |
|---|---|
| Order and length of shots | `edl.json` (portrait: `edl-tall.json`): `[shot, start second, seconds]` |
| Title wording | `titles.cjs`; when they appear is `TITLES` in `edit.py` |
| Which battle moments are shown, and camera moves | `clips.cjs` |
| Interface shots | `ui.cjs` takes the pictures; `CUTS` in `edit.py` frames them |
| Map speed and zoom | `mapfilm.cjs` |
| Music | `music.py` (120 BPM; section changes are written to match the cuts) |
| Balance of music and effects | `mix.py` |

After changing a clip's timing in `clips.cjs`, delete `work/fr/<clip>` so it is filmed again.

`edit.py still out.png 3 12.5 40` (run in `trailer/work`, or with `TALL=1` in `trailer/work-tall`) shows single moments without building the video.

`battles.json` holds the battles that were filmed. 0-5 are from AI wars and the sample battles, 6-11 are the staged
opening over different worlds. The map war is played afresh from a fixed seed, so it will differ once the AI changes.

The fonts, Michroma and Saira, are downloaded from npm (SIL Open Font License).
