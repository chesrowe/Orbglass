# Vorbis setups

`<CRC-32>.bin` is the third header ("setup") libvorbis writes into a file at
one quality, rate and number of channels. The game's sound banks leave it out
and name it by that number (`crates/pricer-bundle/src/sounds.rs`).

- `2767611644.bin`: stereo at 44,100 Hz, quality 0.79. All 16 alert sounds use
  it. Made with libvorbis 1.3.7 (BSD, Xiph.Org); its CRC-32 is its name.

Should a patch pack the sounds another way, Play says so with the new number:
make that setup the same way (python-fsb5's `vorbis_headers.py` lists which
quality and rate give which number).
