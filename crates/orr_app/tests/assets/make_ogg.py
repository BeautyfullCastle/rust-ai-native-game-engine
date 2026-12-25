"""Writes the two Ogg Vorbis files of the tests in src/ogg_vorbis.rs: sine tones made from numbers.

No recording and no sample library is in them, so they are released under CC0 1.0 (public domain).
Needs ffmpeg with libvorbis. Another version of the encoder can write other bytes; the tests check
the length and the shape of the sound, not the bytes.

Run: python crates/orr_app/tests/assets/make_ogg.py
"""
import math
import pathlib
import struct
import subprocess

HERE = pathlib.Path(__file__).parent


def write(name, rate, frames, sides):
    data = b"".join(
        struct.pack("<f", level * math.sin(math.tau * hz * i / rate))
        for i in range(frames) for hz, level in sides)
    subprocess.run(
        ["ffmpeg", "-v", "error", "-y", "-f", "f32le", "-ar", str(rate), "-ac", str(len(sides)), "-i", "-",
         "-map_metadata", "-1", "-fflags", "+bitexact", "-flags:a", "+bitexact",
         "-c:a", "libvorbis", "-q:a", "5", str(HERE / name)],
        input=data, check=True)


write("tone_stereo.ogg", 44_100, 66_150, [(440, 0.5), (660, 0.25)])
write("blip_mono.ogg", 22_050, 2_205, [(440, 0.5)])
